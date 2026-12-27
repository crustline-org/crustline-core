//! What a running game can ask of the player's program.
//!
//! The game never gets the secret of the player. For one server, the one that
//! the player has chosen, it can get tokens and proofs from this program. It
//! finds the program through the variable [`VARIABLE`], so other programs on
//! the machine have no access.
//!
//! A program with a list of servers, such as a launcher, can add a [`Guide`].
//! Then the game can show that list and move the player to another server
//! without a new start.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use anyhow::{Result, ensure};
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use crustline_chip::keeper::{Player, Question};
use crustline_core::announcement::Endpoint;
use crustline_core::join::{Attempt, Place, game_channel};
use crustline_core::picture::{Picture, PictureHash};
use crustline_core::record::{Network, SubjectId};
use crustline_net::loopback::{bearer, local_host};
use crustline_net::outgoing::AddressRange;
use crustline_net::{random, system_clock};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;

use crate::device::{self, Chip};
use crate::join::{Target, join_from, verify_game_server};

/// Tells the game where this program is: `127.0.0.1:PORT/SECRET`.
pub const VARIABLE: &str = "CRUSTLINE_SESSION";

const MAX_BODY: usize = 64 * 1024;

/// The server that the player has chosen, and how to sign in there.
pub struct Visit {
    pub network: Network,
    pub server: SubjectId,
    /// Identity records of the server that are known already.
    pub identity: Vec<Vec<u8>>,
    pub endpoints: Vec<Endpoint>,
    pub allowed: Vec<AddressRange>,
    pub player: Arc<dyn Player>,
    pub nickname: Option<String>,
    pub about: About,
}

/// What the game may know about the server.
#[derive(Clone, Debug, Serialize)]
pub struct About {
    pub server_id: String,
    pub game: String,
    pub name: String,
    pub nickname: Option<String>,
    /// The language that the player reads, such as `ru` or `pt-BR`. Without
    /// it, the game follows the system.
    pub language: Option<String>,
    /// Where the game server is, the best address first.
    pub addresses: Vec<Address>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Address {
    /// `udp`, `tcp` or `quic`.
    pub transport: &'static str,
    pub host: String,
    pub port: u16,
}

/// An answer that may need the network.
pub type Later<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// Knows the other servers that the player may join from inside the game.
pub trait Guide: Send + Sync + 'static {
    /// The servers as the player's program lists them.
    fn servers(&self) -> Later<'_, Vec<Listed>>;

    /// Prepares the visit of another server. Has to refuse every server that
    /// the player could not join from the program itself.
    fn visit(&self, server: SubjectId) -> Later<'_, Visit>;

    /// The picture of a server in the list. `None` if it cannot be found.
    fn picture(&self, _hash: PictureHash) -> Later<'_, Option<Picture>> {
        Box::pin(async { Ok(None) })
    }
}

/// A server in the list for the game. `name`, `players`, `max_players`,
/// `queue`, `languages`, `mode`, `summary` and the text of a ban are the word of the server.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Listed {
    pub server_id: String,
    pub name: String,
    /// `None` if nobody lists the server at the moment.
    pub players: Option<u64>,
    pub max_players: Option<u64>,
    /// Players who wait for a free place.
    pub queue: Option<u64>,
    /// Codes such as `en`.
    pub languages: Vec<String>,
    /// How it is played, such as `Roleplay`.
    pub mode: Option<String>,
    /// What awaits the player, in one line.
    pub summary: Option<String>,
    /// SHA-256 of the picture, which the game can ask for with it.
    pub picture: Option<String>,
    /// Whether the game of the player fits: `yes`, `no` or `unknown`.
    pub fit: &'static str,
    /// Why the game does not fit.
    pub reasons: Vec<String>,
    pub ban: Option<Banned>,
    pub is_favourite: bool,
    /// The game is at this server now. The helper fills it in.
    pub is_current: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Banned {
    pub reason: String,
    /// In Unix milliseconds. `None` for a ban without an end.
    pub expires: Option<u64>,
}

impl Visit {
    fn target(&self) -> Target<'_> {
        Target {
            network: self.network,
            server: self.server,
            identity: &self.identity,
        }
    }
}

pub struct Helper {
    /// Changes only when the game chooses another server.
    visit: RwLock<Arc<Visit>>,
    guide: Option<Arc<dyn Guide>>,
    /// SHA-256, so that the time a comparison takes says nothing.
    password: [u8; 32],
    /// The latest random number for a proof. The game has one connection.
    nonce: Mutex<Option<[u8; 32]>>,
}

impl Helper {
    pub fn new(visit: Visit) -> Self {
        Self {
            visit: RwLock::new(Arc::new(visit)),
            guide: None,
            password: [0; 32],
            nonce: Mutex::default(),
        }
    }

    /// Lets the game list servers and choose another one.
    #[must_use]
    pub fn with_guide(mut self, guide: Arc<dyn Guide>) -> Self {
        self.guide = Some(guide);
        self
    }

    /// Starts to serve the game, and returns the value of [`VARIABLE`] for it.
    pub async fn start(mut self) -> Result<String> {
        let password = hex::encode(random::<32>()?);
        self.password = Sha256::digest(&password).into();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let session = format!("{}/{}", listener.local_addr()?, password);
        let helper = Arc::new(self);
        let router = Router::new()
            .route("/game/v1/info", get(info))
            .route("/game/v1/token", post(token))
            .route("/game/v1/hello", post(hello))
            .route("/game/v1/prove", post(prove))
            .route("/game/v1/servers", get(servers))
            .route("/game/v1/pictures/{hash}", get(picture))
            .route("/game/v1/choose", post(choose))
            .layer(DefaultBodyLimit::max(MAX_BODY))
            .layer(from_fn_with_state(helper.clone(), only_the_game))
            .with_state(helper);
        tokio::spawn(async move { axum::serve(listener, router).await });
        Ok(session)
    }

    fn visit(&self) -> Arc<Visit> {
        let visit = self.visit.read().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(&visit)
    }

    fn guide(&self) -> Result<&dyn Guide, Refusal> {
        let message = "the program that started the game has no list of servers".into();
        let missing = Refusal(StatusCode::NOT_FOUND, "not_offered", message);
        self.guide.as_deref().ok_or(missing)
    }

    /// From now on, tokens and proofs are for this server. A proof that was
    /// begun for the server before is worth nothing.
    fn move_to(&self, visit: Visit) -> About {
        let about = visit.about.clone();
        *self.visit.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(visit);
        self.lock_nonce().take();
        about
    }

    fn prove(&self, request: &Proof) -> Result<Value> {
        let visit = self.visit();
        let nonce = self.lock_nonce().take();
        let Some(client_nonce) = nonce else {
            anyhow::bail!("ask for a hello first, and once for each proof");
        };
        let challenge = &request.challenge;
        let attempt = Attempt {
            place: Place::Game,
            network: visit.network,
            server: visit.server,
            client_nonce,
            server_nonce: parse(&challenge.server_nonce)?,
            channel: game_channel(&hex::decode(&request.binding)?),
            expires: challenge.expires,
        };
        let identity = challenge.identity.iter().map(hex::decode);
        let identity = identity.collect::<Result<Vec<_>, _>>()?;
        let signature = parse(&challenge.signature)?;
        let target = visit.target();
        verify_game_server(&target, &attempt, &identity, &signature, system_clock())?;
        let player = visit.player.key(visit.server)?;
        let answer = visit.player.sign(&Question {
            attempt: attempt.clone(),
            proof: signature,
            known: visit.identity.clone(),
            shown: identity,
        })?;
        Ok(json!({
            "server_nonce": challenge.server_nonce,
            "player": hex::encode(player),
            "signature": hex::encode(answer),
            "nickname": visit.nickname,
        }))
    }

    fn lock_nonce(&self) -> std::sync::MutexGuard<'_, Option<[u8; 32]>> {
        self.nonce.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn parse<const N: usize>(text: &str) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    ensure!(
        hex::decode_to_slice(text, &mut bytes).is_ok(),
        "the challenge of the server is malformed"
    );
    Ok(bytes)
}

struct Refusal(StatusCode, &'static str, String);

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let Self(status, error, message) = self;
        (status, Json(json!({ "error": error, "message": message }))).into_response()
    }
}

impl From<JsonRejection> for Refusal {
    fn from(rejection: JsonRejection) -> Self {
        Self(StatusCode::BAD_REQUEST, "malformed", rejection.body_text())
    }
}

impl From<anyhow::Error> for Refusal {
    fn from(error: anyhow::Error) -> Self {
        Self(StatusCode::FORBIDDEN, "refused", format!("{error:#}"))
    }
}

async fn only_the_game(
    State(helper): State<Arc<Helper>>,
    request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    let is_game = local_host(headers).is_some()
        && !headers.contains_key(header::ORIGIN)
        && bearer(headers)
            .is_some_and(|password| Sha256::digest(password).as_slice() == helper.password);
    if is_game {
        next.run(request).await
    } else {
        let message = "only the game that this program has started may ask".into();
        Refusal(StatusCode::UNAUTHORIZED, "no_access", message).into_response()
    }
}

async fn info(State(helper): State<Arc<Helper>>) -> Json<About> {
    Json(helper.visit().about.clone())
}

async fn servers(State(helper): State<Arc<Helper>>) -> Result<Json<Value>, Refusal> {
    let mut servers = helper.guide()?.servers().await?;
    let current = helper.visit();
    for server in &mut servers {
        server.is_current = server.server_id == current.about.server_id;
    }
    Ok(Json(json!({ "servers": servers })))
}

async fn picture(
    State(helper): State<Arc<Helper>>,
    Path(hash): Path<String>,
) -> Result<Response, Refusal> {
    let mut bytes = [0; 32];
    if hex::decode_to_slice(&hash, &mut bytes).is_err() {
        let message = "a picture is named by 64 hexadecimal digits".into();
        return Err(Refusal(StatusCode::BAD_REQUEST, "malformed", message));
    }
    let hash = PictureHash(bytes);
    let picture = helper.guide()?.picture(hash).await?;
    let Some(picture) = picture.filter(|picture| picture.hash() == hash) else {
        let message = "the picture was not found".into();
        return Err(Refusal(StatusCode::NOT_FOUND, "not_found", message));
    };
    let kind = [(header::CONTENT_TYPE, picture.format().media_type())];
    Ok((kind, picture.into_bytes()).into_response())
}

#[derive(Deserialize)]
struct Choice {
    server_id: String,
}

/// Answers like `info`, about the new server.
async fn choose(
    State(helper): State<Arc<Helper>>,
    body: Result<Json<Choice>, JsonRejection>,
) -> Result<Json<About>, Refusal> {
    let Json(choice) = body?;
    let guide = helper.guide()?;
    let mut server = SubjectId([0; 32]);
    if hex::decode_to_slice(&choice.server_id, &mut server.0).is_err() {
        let message = "server_id has to be 64 hexadecimal digits".into();
        return Err(Refusal(StatusCode::BAD_REQUEST, "malformed", message));
    }
    let visit = guide.visit(server).await?;
    if visit.server != server {
        return Err(anyhow::anyhow!("the visit is for another server").into());
    }
    Ok(Json(helper.move_to(visit)))
}

/// Signs in again, because the first token may be too old by now.
async fn token(State(helper): State<Arc<Helper>>) -> Result<Json<Value>, Refusal> {
    let visit = helper.visit();
    let target = visit.target();
    let chip = device::this_computer();
    let joined = join_from(
        &target,
        &visit.endpoints,
        &visit.allowed,
        visit.player.as_ref(),
        system_clock(),
        visit.nickname.as_deref(),
        chip.as_ref().map(|chip| chip as &dyn Chip),
    );
    let token = joined.await?.token;
    let token = token.ok_or_else(|| anyhow::anyhow!("this server is too old to give tokens"))?;
    Ok(Json(
        json!({ "token": token.text, "expires": token.expires }),
    ))
}

async fn hello(State(helper): State<Arc<Helper>>) -> Result<Json<Value>, Refusal> {
    let nonce = random()?;
    *helper.lock_nonce() = Some(nonce);
    Ok(Json(json!({ "client_nonce": hex::encode(nonce) })))
}

#[derive(Deserialize)]
struct Proof {
    binding: String,
    challenge: Challenge,
}

#[derive(Deserialize)]
struct Challenge {
    server_nonce: String,
    expires: u64,
    identity: Vec<String>,
    signature: String,
}

async fn prove(
    State(helper): State<Arc<Helper>>,
    body: Result<Json<Proof>, JsonRejection>,
) -> Result<Json<Value>, Refusal> {
    let Json(question) = body?;
    Ok(Json(helper.prove(&question)?))
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    use crustline_core::picture::Size;

    use super::*;
    use crustline_core::phrase::Entropy;

    fn visit_of(id: u8) -> Visit {
        let about = About {
            server_id: hex::encode([id; 32]),
            game: "org.example.game".into(),
            name: "Example".into(),
            nickname: Some("Alice".into()),
            language: Some("ru".into()),
            addresses: Vec::new(),
        };
        Visit {
            network: Network([0; 8]),
            server: SubjectId([id; 32]),
            identity: Vec::new(),
            endpoints: Vec::new(),
            allowed: Vec::new(),
            player: Arc::new(Entropy::new([7; 32])),
            nickname: about.nickname.clone(),
            about,
        }
    }

    async fn start() -> (String, String) {
        start_with(Helper::new(visit_of(0))).await
    }

    async fn start_with(helper: Helper) -> (String, String) {
        let session = helper.start().await.unwrap();
        let (address, password) = session.split_once('/').unwrap();
        (address.into(), password.into())
    }

    /// Lists the servers 0 and 1, and lets the player in at those only.
    struct TwoServers;

    impl Guide for TwoServers {
        fn servers(&self) -> Later<'_, Vec<Listed>> {
            let listed = |id: u8| Listed {
                server_id: hex::encode([id; 32]),
                fit: "yes",
                ..Listed::default()
            };
            Box::pin(async move { Ok(vec![listed(0), listed(1)]) })
        }

        fn visit(&self, server: SubjectId) -> Later<'_, Visit> {
            Box::pin(async move {
                ensure!(server.0[0] < 2, "the player is banned there");
                Ok(visit_of(server.0[0]))
            })
        }

        /// Always gives the same one, whatever it was asked for.
        fn picture(&self, _hash: PictureHash) -> Later<'_, Option<Picture>> {
            Box::pin(async { Ok(Some(small_picture())) })
        }
    }

    #[tokio::test]
    async fn the_game_moves_to_a_server_that_the_guide_allows() {
        let helper = Helper::new(visit_of(0)).with_guide(Arc::new(TwoServers));
        let (address, password) = start_with(helper).await;
        let headers = [
            format!("Host: {address}"),
            format!("Authorization: Bearer {password}"),
        ];
        let (first, second, third) = (hex::encode([0; 32]), hex::encode([1; 32]), "02".repeat(32));
        let choice = |id: &str| json!({ "server_id": id }).to_string();

        let (status, answer) = ask(&address, "GET /game/v1/servers", &headers, "").await;
        assert_eq!(status, 200);
        assert_eq!(current(&answer), [first.as_str()]);

        let (status, answer) =
            ask(&address, "POST /game/v1/choose", &headers, &choice(&third)).await;
        assert_eq!(status, 403);
        assert!(answer.contains("banned"));
        let (status, _) = ask(&address, "POST /game/v1/choose", &headers, &choice("zz")).await;
        assert_eq!(status, 400);
        let (_, answer) = ask(&address, "GET /game/v1/info", &headers, "").await;
        assert!(answer.contains(&first), "a refused choice changes nothing");

        let (status, answer) =
            ask(&address, "POST /game/v1/choose", &headers, &choice(&second)).await;
        assert_eq!(status, 200);
        assert!(answer.contains(&second));
        let (_, answer) = ask(&address, "GET /game/v1/info", &headers, "").await;
        assert!(answer.contains(&second) && !answer.contains(&first));
        let (_, answer) = ask(&address, "GET /game/v1/servers", &headers, "").await;
        assert_eq!(current(&answer), [second]);
    }

    #[tokio::test]
    async fn the_game_gets_the_pictures_that_the_guide_finds() {
        let helper = Helper::new(visit_of(0)).with_guide(Arc::new(TwoServers));
        let (address, password) = start_with(helper).await;
        let headers = [
            format!("Host: {address}"),
            format!("Authorization: Bearer {password}"),
        ];
        let known = hex::encode(small_picture().hash().0);
        let other = "01".repeat(32);
        for (hash, expected) in [(known.as_str(), 200), (&other, 404), ("zz", 400)] {
            let request = format!("GET /game/v1/pictures/{hash}");
            let (status, answer) = ask(&address, &request, &headers, "").await;
            assert_eq!(status, expected, "{hash}");
            assert_eq!(answer.contains("content-type: image/png"), status == 200);
        }
    }

    fn small_picture() -> Picture {
        let bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x01\0\0\0\x01";
        Picture::new(bytes.to_vec(), Size::List).unwrap()
    }

    /// The ids of the servers that an answer marks as current.
    fn current(answer: &str) -> Vec<String> {
        let body = answer.split_once("\r\n\r\n").unwrap().1;
        let body: Value = serde_json::from_str(body).unwrap();
        let servers = body["servers"].as_array().unwrap().iter();
        let current = servers.filter(|server| server["is_current"] == true);
        current
            .map(|server| server["server_id"].as_str().unwrap().to_owned())
            .collect()
    }

    #[tokio::test]
    async fn without_a_guide_the_game_stays_at_its_server() {
        let (address, password) = start().await;
        let headers = [
            format!("Host: {address}"),
            format!("Authorization: Bearer {password}"),
        ];
        let choice = json!({ "server_id": "01".repeat(32) }).to_string();
        for request in ["GET /game/v1/servers", "POST /game/v1/choose"] {
            let (status, answer) = ask(&address, request, &headers, &choice).await;
            assert_eq!(status, 404, "{request}");
            assert!(answer.contains("not_offered"));
        }
        let (_, answer) = ask(&address, "GET /game/v1/info", &headers, "").await;
        assert!(answer.contains(&"00".repeat(32)) && answer.contains("\"language\":\"ru\""));
    }

    /// Returns the status and the whole answer.
    async fn ask(address: &str, request: &str, headers: &[String], body: &str) -> (u16, String) {
        let headers: String = headers.iter().map(|line| format!("{line}\r\n")).collect();
        let length = body.len();
        let request = format!(
            "{request} HTTP/1.1\r\n{headers}Content-Type: application/json\r\n\
             Content-Length: {length}\r\nConnection: close\r\n\r\n{body}"
        );
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).await.unwrap();
        // A picture is not text.
        let answer = String::from_utf8_lossy(&answer).into_owned();
        (answer[9..12].parse().unwrap(), answer)
    }

    #[tokio::test]
    async fn only_the_started_game_gets_answers() {
        let (address, password) = start().await;
        let host = format!("Host: {address}");
        let right = format!("Authorization: Bearer {password}");
        let wrong = format!("Authorization: Bearer {}", "0".repeat(64));
        let foreign_host = "Host: example.org".to_owned();
        let origin = "Origin: http://localhost".to_owned();
        let info = "GET /game/v1/info";

        let (status, answer) = ask(&address, info, &[host.clone(), right.clone()], "").await;
        assert_eq!(status, 200);
        assert!(answer.contains("\"nickname\":\"Alice\""));
        for headers in [
            vec![host.clone()],
            vec![host.clone(), wrong],
            vec![foreign_host, right.clone()],
            vec![host, right, origin],
        ] {
            let (status, answer) = ask(&address, info, &headers, "").await;
            assert_eq!(status, 401, "{headers:?}");
            assert!(!answer.contains("Alice"));
        }
    }

    #[tokio::test]
    async fn a_server_without_an_identity_gets_no_proof() {
        let (address, password) = start().await;
        let headers = [
            format!("Host: {address}"),
            format!("Authorization: Bearer {password}"),
        ];
        let question = json!({
            "binding": "11".repeat(32),
            "challenge": {
                "server_nonce": "22".repeat(32),
                "expires": u64::MAX,
                "identity": [],
                "signature": "33".repeat(64),
            },
        })
        .to_string();
        let prove = "POST /game/v1/prove";

        let (status, answer) = ask(&address, prove, &headers, &question).await;
        assert!(status == 403 && answer.contains("ask for a hello first"));
        let (status, _) = ask(&address, "POST /game/v1/hello", &headers, "").await;
        assert_eq!(status, 200);
        let (status, answer) = ask(&address, prove, &headers, &question).await;
        assert!(status == 403 && !answer.contains("hello"), "{answer}");
        // One hello is good for one attempt.
        let (_, answer) = ask(&address, prove, &headers, &question).await;
        assert!(answer.contains("ask for a hello first"));
    }
}
