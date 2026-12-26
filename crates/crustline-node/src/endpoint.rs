//! Where players sign in: HTTPS with a certificate that nobody has to trust,
//! because the node proves with its working key that the certificate is its
//! own.
//!
//! The message formats are provisional.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use anyhow::Result;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use crustline_core::cbor::{self, Value};
use crustline_core::compat::Descriptor;
use crustline_core::join::{Attempt, Place, game_channel};
use crustline_core::record::{Network, SubjectId};
use crustline_net::hub::HubAddress;
use crustline_net::identity::LocalIdentity;
use crustline_net::random;
use crustline_net::server::{Limits, serve};
use crustline_net::tls::Certificate;
use ed25519_dalek::SigningKey;
use tokio::net::TcpListener;

use crate::accounts::{Accounts, Ban, DeviceRule, SignIn};
use crate::events::{Event, Events};
use crate::newest::Newest;
use crate::tokens::{Redeemed, Tokens, Visitor};

/// How long a player has to answer, in milliseconds.
const ATTEMPT_LIFETIME: u64 = 30_000;
/// Most attempts that are open at the same time. To push out the attempt of a
/// player, strangers have to begin this many between the two requests of it.
const MAX_ATTEMPTS: usize = 10_000;
/// A sign-in takes two requests.
const LIFETIME: Duration = Duration::from_secs(60);
const MAX_BODY: usize = 1024;
/// Longest nickname in characters.
const MAX_NICKNAME: usize = 24;
/// Most Hubs that players are told about.
const MAX_HUBS: usize = 16;
/// Most players that the test room shows.
const MAX_LISTED: usize = 100;

type Room = Vec<[u8; 32]>;
type Clock = Box<dyn Fn() -> u64 + Send + Sync>;
type HubSource = Box<dyn Fn() -> Vec<HubAddress> + Send + Sync>;

pub struct Endpoint {
    network: Network,
    server: SubjectId,
    key: SigningKey,
    /// The inception and the delegation, for players that do not have them.
    identity: Vec<Vec<u8>>,
    certificate: Certificate,
    clock: Clock,
    attempts: Mutex<Newest<[u8; 32], Attempt>>,
    accounts: Mutex<Accounts>,
    /// With which players enter the game.
    tokens: Mutex<Tokens>,
    events: Events,
    /// What the game has said that it needs.
    compat: Mutex<Option<Descriptor>>,
    /// The built-in test room: players who signed in, with the latest last.
    room: Mutex<Room>,
    hubs: OnceLock<HubSource>,
}

impl Endpoint {
    pub fn new(
        identity: &LocalIdentity,
        accounts: Accounts,
        clock: impl Fn() -> u64 + Send + Sync + 'static,
    ) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            network: identity.network(),
            server: identity.id(),
            key: identity.key().clone(),
            identity: identity.records().map(|record| record.wire().into()).into(),
            certificate: Certificate::generate()?,
            clock: Box::new(clock),
            attempts: Mutex::new(Newest::new(MAX_ATTEMPTS)),
            accounts: Mutex::new(accounts),
            tokens: Mutex::default(),
            events: Events::new()?,
            compat: Mutex::default(),
            room: Mutex::default(),
            hubs: OnceLock::new(),
        }))
    }

    /// Where to get the Hubs that players are told about. Until then, they are
    /// told about none.
    pub fn show_hubs(&self, source: impl Fn() -> Vec<HubAddress> + Send + Sync + 'static) {
        let _ = self.hubs.set(Box::new(source));
    }

    /// Serves players until `stop` completes.
    pub async fn serve(self: Arc<Self>, listener: TcpListener, stop: impl Future<Output = ()>) {
        let certificate = self.certificate.clone();
        let router = Router::new()
            .route("/crustline/v1/join/begin", post(begin))
            .route("/crustline/v1/join/finish", post(finish))
            .route("/crustline/v1/hubs", get(hubs))
            .layer(DefaultBodyLimit::max(MAX_BODY))
            .with_state(self);
        let limits = Limits {
            lifetime: LIFETIME,
            ..Limits::default()
        };
        serve(listener, certificate, router, limits, stop).await;
    }

    /// Proves to a player that one of our connections ends here.
    fn open(&self, place: Place, client_nonce: [u8; 32], channel: [u8; 32]) -> Result<Challenge> {
        let now = (self.clock)();
        let attempt = Attempt {
            place,
            network: self.network,
            server: self.server,
            client_nonce,
            server_nonce: random()?,
            channel,
            expires: now + ATTEMPT_LIFETIME,
        };
        let challenge = Challenge {
            server_nonce: attempt.server_nonce,
            expires: attempt.expires,
            identity: self.identity.clone(),
            signature: attempt.sign_as_node(&self.key),
        };
        lock(&self.attempts).insert(attempt.server_nonce, attempt);
        Ok(challenge)
    }

    fn begin(&self, client_nonce: [u8; 32]) -> Result<Value, Failure> {
        let challenge = self.open(Place::Node, client_nonce, self.certificate.channel());
        let challenge = challenge.map_err(Failure::Internal)?;
        let mut answer = vec![
            (Value::Uint(0), Value::Bytes(challenge.server_nonce.into())),
            (Value::Uint(1), Value::Uint(challenge.expires)),
            (
                Value::Uint(2),
                Value::Array(challenge.identity.into_iter().map(Value::Bytes).collect()),
            ),
            (Value::Uint(3), Value::Bytes(challenge.signature.into())),
        ];
        let compat = lock(&self.compat).as_ref().map(Descriptor::to_value);
        answer.extend(compat.map(|compat| (Value::Uint(4), compat)));
        Ok(Value::Map(answer))
    }

    /// Admits a player who has proven who they are. Returns the visitor and
    /// everybody in the test room.
    fn admit(
        &self,
        place: Place,
        answer: &Proof,
        now: u64,
    ) -> Result<(Visitor, MutexGuard<'_, Room>), Refused> {
        // Removed before anything else, so that an attempt counts only once.
        let attempt = lock(&self.attempts).remove(&answer.server_nonce);
        let attempt = attempt
            .filter(|attempt| attempt.place == place && attempt.expires > now)
            .ok_or(Refused::Unproven(
                "this attempt is unknown, used or too old",
            ))?;
        let (player, nickname) = (answer.player, answer.nickname.as_deref());
        if !attempt.is_signed_by_player(&player, &answer.signature) {
            return Err(Refused::Unproven("the signature is wrong"));
        }
        if !nickname.is_none_or(is_nickname) {
            return Err(Refused::Unproven("this nickname is not possible"));
        }
        // The room is locked first, so that a ban cannot come in between.
        let mut room = lock(&self.room);
        let is_new = match lock(&self.accounts).sign_in(&player, nickname, now) {
            Ok(SignIn::New) => true,
            Ok(SignIn::Known) => false,
            Ok(SignIn::Banned(ban)) => return Err(Refused::Banned(ban)),
            Err(error) => return Err(Refused::Internal(error)),
        };
        room.retain(|known| *known != player);
        if room.len() >= MAX_LISTED {
            room.remove(0);
        }
        room.push(player);
        let visitor = Visitor {
            player,
            nickname: answer.nickname.clone(),
            is_new,
        };
        Ok((visitor, room))
    }

    /// Begins a sign-in inside a connection of the game. `binding` is what only
    /// the two ends of that connection know.
    pub fn begin_in_game(&self, client_nonce: [u8; 32], binding: &[u8]) -> Result<Challenge> {
        self.open(Place::Game, client_nonce, game_channel(binding))
    }

    /// Completes a sign-in inside a connection of the game. Waits for the disk.
    pub fn finish_in_game(&self, answer: &Proof) -> Result<Visitor, Refused> {
        let admitted = self.admit(Place::Game, answer, (self.clock)());
        admitted.map(|(visitor, _room)| visitor)
    }

    pub fn set_compat(&self, compat: Option<Descriptor>) {
        *lock(&self.compat) = compat;
    }

    fn finish(&self, answer: &Proof) -> Result<Value, Failure> {
        let now = (self.clock)();
        let admitted = self.admit(Place::Node, answer, now);
        let (visitor, room) = admitted.map_err(|refused| match refused {
            Refused::Unproven(reason) => Failure::Refused(reason.into()),
            Refused::Banned(ban) => Failure::Refused(refusal(&ban, now)),
            Refused::Internal(error) => Failure::Internal(error),
        })?;
        let is_new = visitor.is_new;
        // While the room is locked, so that a ban finds the token.
        let issued = lock(&self.tokens).issue(visitor, now);
        let (token, expires) = issued.map_err(Failure::Internal)?;
        let present = room.iter().map(|player| Value::Bytes(player.to_vec()));
        Ok(Value::Map(vec![
            (Value::Uint(0), Value::Bool(is_new)),
            (Value::Uint(1), Value::Array(present.collect())),
            (Value::Uint(2), Value::text(&token)),
            (Value::Uint(3), Value::Uint(expires)),
        ]))
    }

    /// Reads or changes the accounts. Waits for the disk.
    pub fn with_accounts<T>(&self, action: impl FnOnce(&mut Accounts) -> T) -> T {
        action(&mut lock(&self.accounts))
    }

    pub fn network(&self) -> Network {
        self.network
    }

    pub fn server(&self) -> SubjectId {
        self.server
    }

    /// What the game has to hear of.
    pub fn events(&self) -> &Events {
        &self.events
    }

    /// Exchanges the token of a player who enters the game. Does not wait for
    /// the disk.
    pub fn redeem(&self, token: &str) -> Redeemed {
        let now = (self.clock)();
        lock(&self.tokens).redeem(token, now)
    }

    /// The player has left the game.
    pub fn leave(&self, player: &[u8; 32]) {
        lock(&self.room).retain(|present| present != player);
    }

    /// The bans that keep any of these players out now.
    pub fn active_bans(&self, players: &[[u8; 32]]) -> Result<Vec<Ban>> {
        let now = (self.clock)();
        let accounts = lock(&self.accounts);
        let bans = players
            .iter()
            .map(|player| accounts.active_ban(player, now).transpose());
        bans.flatten().collect()
    }

    /// Bans a player and shows them out. Returns whether the player is known.
    pub fn ban(
        &self,
        player: &[u8; 32],
        reason: &str,
        expires: Option<u64>,
        now: u64,
    ) -> Result<bool> {
        let mut room = lock(&self.room);
        let is_known =
            lock(&self.accounts).ban(player, reason, expires, Some(DeviceRule::default()), now)?;
        room.retain(|present| present != player);
        if is_known {
            let ban = Ban {
                player: *player,
                reason: reason.into(),
                created: now,
                expires,
                lifted: None,
            };
            // In this order, so that the game hears of the ban after it has let
            // in a player whose token was just in time.
            lock(&self.tokens).ban(&ban);
            self.events.add(Event::Ban((&ban).into()));
        }
        Ok(is_known)
    }
}

/// What a player gets at the beginning.
pub struct Challenge {
    pub server_nonce: [u8; 32],
    pub expires: u64,
    pub identity: Vec<Vec<u8>>,
    pub signature: [u8; 64],
}

/// What a player returns.
pub struct Proof {
    pub server_nonce: [u8; 32],
    pub player: [u8; 32],
    pub signature: [u8; 64],
    pub nickname: Option<String>,
}

pub enum Refused {
    /// The reason is for people.
    Unproven(&'static str),
    Banned(Ban),
    Internal(anyhow::Error),
}

/// What a banned player is told.
fn refusal(ban: &Ban, now: u64) -> String {
    let mut text = String::from("you are banned from this server");
    if let Some(expires) = ban.expires {
        let minutes = expires.saturating_sub(now).div_ceil(60_000);
        let (count, unit) = match minutes {
            0..120 => (minutes, "min"),
            120..2880 => (minutes.div_ceil(60), "h"),
            _ => (minutes.div_ceil(1440), "days"),
        };
        text.push_str(&format!(" for another {count} {unit}"));
    }
    if !ban.reason.is_empty() {
        text.push_str(": ");
        text.push_str(&ban.reason);
    }
    text
}

/// Every change under these locks is a single step, so a panic elsewhere
/// leaves nothing half done.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

enum Failure {
    Malformed,
    Refused(String),
    Internal(anyhow::Error),
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        match self {
            Self::Malformed => StatusCode::BAD_REQUEST.into_response(),
            Self::Refused(reason) => (StatusCode::FORBIDDEN, reason).into_response(),
            Self::Internal(error) => {
                eprintln!("a sign-in failed: {error:#}");
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        }
    }
}

fn read(body: &[u8]) -> Result<Vec<Value>, Failure> {
    match cbor::decode(body) {
        Ok(Value::Array(items)) => Ok(items),
        _ => Err(Failure::Malformed),
    }
}

fn byte_strings<const N: usize>(items: Vec<Value>) -> Result<[Vec<u8>; N], Failure> {
    let items = items.into_iter().map(|item| match item {
        Value::Bytes(bytes) => Some(bytes),
        _ => None,
    });
    let items = items
        .collect::<Option<Vec<_>>>()
        .ok_or(Failure::Malformed)?;
    items.try_into().map_err(|_| Failure::Malformed)
}

fn sized<const N: usize>(bytes: Vec<u8>) -> Result<[u8; N], Failure> {
    bytes.try_into().map_err(|_| Failure::Malformed)
}

/// One short line of characters that every game can show.
fn is_nickname(text: &str) -> bool {
    (1..=MAX_NICKNAME).contains(&text.len())
        && text.bytes().all(|byte| (b' '..=b'~').contains(&byte))
        && text.trim() == text
}

fn answer(value: &Value) -> Response {
    let kind = [(header::CONTENT_TYPE, "application/cbor")];
    (kind, cbor::encode(value)).into_response()
}

/// Hubs that show this server. A player who knows them finds it again after it
/// has moved. Private servers have none.
async fn hubs(State(endpoint): State<Arc<Endpoint>>) -> Response {
    let hubs = endpoint.hubs.get().map(|source| source());
    let hubs = hubs.into_iter().flatten();
    let hubs = hubs.take(MAX_HUBS);
    let hubs = hubs.map(|hub| Value::Text(hub.to_full_text()));
    answer(&Value::Array(hubs.collect()))
}

async fn begin(State(endpoint): State<Arc<Endpoint>>, body: Bytes) -> Result<Response, Failure> {
    let [client_nonce] = byte_strings(read(&body)?)?;
    Ok(answer(&endpoint.begin(sized(client_nonce)?)?))
}

async fn finish(State(endpoint): State<Arc<Endpoint>>, body: Bytes) -> Result<Response, Failure> {
    let mut items = read(&body)?;
    let nickname = match items.len() {
        4 => items.pop(),
        _ => None,
    };
    let nickname = match nickname {
        None => None,
        Some(Value::Text(text)) => Some(text),
        Some(_) => return Err(Failure::Malformed),
    };
    let [server_nonce, player, signature] = byte_strings(items)?;
    let proof = Proof {
        server_nonce: sized(server_nonce)?,
        player: sized(player)?,
        signature: sized(signature)?,
        nickname,
    };
    // Waits for the disk.
    let task = move || endpoint.finish(&proof);
    let result = tokio::task::spawn_blocking(task).await;
    let value = result.map_err(|error| Failure::Internal(error.into()))??;
    Ok(answer(&value))
}

#[cfg(test)]
mod tests {
    use crustline_core::join::player_key;
    use crustline_core::phrase::Entropy;

    use super::*;

    #[test]
    fn strangers_cannot_keep_players_out() {
        let dir = tempfile::tempdir().unwrap();
        let (path, secret) = (dir.path().join("identity"), Entropy::new([1; 32]));
        let identity = LocalIdentity::create(&path, Network([1; 8]), &secret, 1000).unwrap();
        let endpoint = Endpoint::new(&identity, Accounts::in_memory().unwrap(), || 1000).unwrap();
        let begin = || {
            let Ok(Value::Map(answer)) = endpoint.begin([0; 32]) else {
                panic!("the attempt was refused");
            };
            let Value::Bytes(nonce) = &answer[0].1 else {
                unreachable!();
            };
            <[u8; 32]>::try_from(nonce.as_slice()).unwrap()
        };
        let key = player_key(&secret, endpoint.server);
        let finish = |server_nonce| {
            let attempt = Attempt {
                place: Place::Node,
                network: endpoint.network,
                server: endpoint.server,
                client_nonce: [0; 32],
                server_nonce,
                channel: endpoint.certificate.channel(),
                expires: 1000 + ATTEMPT_LIFETIME,
            };
            let player = key.verifying_key().to_bytes();
            let signature = attempt.sign_as_player(&key);
            endpoint.finish(&Proof {
                server_nonce,
                player,
                signature,
                nickname: None,
            })
        };
        let oldest = begin();
        for _ in 1..MAX_ATTEMPTS {
            begin();
        }
        assert!(finish(begin()).is_ok());
        assert!(finish(oldest).is_err());
    }
}
