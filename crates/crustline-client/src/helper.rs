//! What a running game can ask of the player's program.
//!
//! The game never gets the secret of the player. For one server, the one that
//! the player has chosen, it can get tokens and proofs from this program. It
//! finds the program through the variable [`VARIABLE`], so other programs on
//! the machine have no access.

use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Result, ensure};
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use crustline_core::announcement::Endpoint;
use crustline_core::join::{Attempt, Place, game_channel, player_key};
use crustline_core::phrase::Entropy;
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
    pub secret: Entropy,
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

pub struct Helper {
    visit: Visit,
    /// SHA-256, so that the time a comparison takes says nothing.
    password: [u8; 32],
    /// The latest random number for a proof. The game has one connection.
    nonce: Mutex<Option<[u8; 32]>>,
}

impl Helper {
    pub fn new(visit: Visit) -> Self {
        Self {
            visit,
            password: [0; 32],
            nonce: Mutex::default(),
        }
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
            .layer(DefaultBodyLimit::max(MAX_BODY))
            .layer(from_fn_with_state(helper.clone(), only_the_game))
            .with_state(helper);
        tokio::spawn(async move { axum::serve(listener, router).await });
        Ok(session)
    }

    fn target(&self) -> Target<'_> {
        Target {
            network: self.visit.network,
            server: self.visit.server,
            identity: &self.visit.identity,
        }
    }

    fn prove(&self, request: &Question) -> Result<Value> {
        let nonce = self.lock_nonce().take();
        let Some(client_nonce) = nonce else {
            anyhow::bail!("ask for a hello first, and once for each proof");
        };
        let challenge = &request.challenge;
        let attempt = Attempt {
            place: Place::Game,
            network: self.visit.network,
            server: self.visit.server,
            client_nonce,
            server_nonce: parse(&challenge.server_nonce)?,
            channel: game_channel(&hex::decode(&request.binding)?),
            expires: challenge.expires,
        };
        let identity = challenge.identity.iter().map(hex::decode);
        let identity = identity.collect::<Result<Vec<_>, _>>()?;
        let signature = parse(&challenge.signature)?;
        let target = self.target();
        verify_game_server(&target, &attempt, &identity, &signature, system_clock())?;
        let key = player_key(&self.visit.secret, self.visit.server);
        Ok(json!({
            "server_nonce": challenge.server_nonce,
            "player": hex::encode(key.verifying_key().to_bytes()),
            "signature": hex::encode(attempt.sign_as_player(&key)),
            "nickname": self.visit.nickname,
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
    Json(helper.visit.about.clone())
}

/// Signs in again, because the first token may be too old by now.
async fn token(State(helper): State<Arc<Helper>>) -> Result<Json<Value>, Refusal> {
    let visit = &helper.visit;
    let target = helper.target();
    let chip = device::this_computer();
    let joined = join_from(
        &target,
        &visit.endpoints,
        &visit.allowed,
        &visit.secret,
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
struct Question {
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
    body: Result<Json<Question>, JsonRejection>,
) -> Result<Json<Value>, Refusal> {
    let Json(question) = body?;
    Ok(Json(helper.prove(&question)?))
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    use super::*;

    async fn start() -> (String, String) {
        let about = About {
            server_id: "00".repeat(32),
            game: "org.example.game".into(),
            name: "Example".into(),
            nickname: Some("Alice".into()),
            addresses: Vec::new(),
        };
        let visit = Visit {
            network: Network([0; 8]),
            server: SubjectId([0; 32]),
            identity: Vec::new(),
            endpoints: Vec::new(),
            allowed: Vec::new(),
            secret: Entropy::new([7; 32]),
            nickname: about.nickname.clone(),
            about,
        };
        let session = Helper::new(visit).start().await.unwrap();
        let (address, password) = session.split_once('/').unwrap();
        (address.into(), password.into())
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
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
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
