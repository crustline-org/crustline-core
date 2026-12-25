//! Where players sign in: HTTPS with a certificate that nobody has to trust,
//! because the node proves with its working key that the certificate is its
//! own.
//!
//! The message formats are provisional.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use anyhow::Result;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use crustline_core::cbor::{self, Value};
use crustline_core::join::Attempt;
use crustline_core::record::{Network, SubjectId};
use crustline_net::identity::LocalIdentity;
use crustline_net::random;
use crustline_net::server::{Limits, serve};
use crustline_net::tls::Certificate;
use ed25519_dalek::SigningKey;
use tokio::net::TcpListener;

use crate::accounts::{Accounts, Ban, SignIn};

/// How long a player has to answer, in milliseconds.
const ATTEMPT_LIFETIME: u64 = 30_000;
/// Most attempts that are open at the same time.
const MAX_ATTEMPTS: usize = 10_000;
/// A sign-in takes two requests.
const LIFETIME: Duration = Duration::from_secs(60);
const MAX_BODY: usize = 1024;
/// Most players that the test room shows.
const MAX_LISTED: usize = 100;

type Clock = Box<dyn Fn() -> u64 + Send + Sync>;

pub struct Endpoint {
    network: Network,
    server: SubjectId,
    key: SigningKey,
    /// The inception and the delegation, for players that do not have them.
    identity: Vec<Vec<u8>>,
    certificate: Certificate,
    clock: Clock,
    attempts: Mutex<BTreeMap<[u8; 32], Attempt>>,
    accounts: Mutex<Accounts>,
    /// The built-in test room: players who signed in, with the latest last.
    room: Mutex<Vec<[u8; 32]>>,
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
            attempts: Mutex::default(),
            accounts: Mutex::new(accounts),
            room: Mutex::default(),
        }))
    }

    /// Serves players until `stop` completes.
    pub async fn serve(self: Arc<Self>, listener: TcpListener, stop: impl Future<Output = ()>) {
        let certificate = self.certificate.clone();
        let router = Router::new()
            .route("/crustline/v1/join/begin", post(begin))
            .route("/crustline/v1/join/finish", post(finish))
            .layer(DefaultBodyLimit::max(MAX_BODY))
            .with_state(self);
        let limits = Limits {
            lifetime: LIFETIME,
            ..Limits::default()
        };
        serve(listener, certificate, router, limits, stop).await;
    }

    fn begin(&self, client_nonce: [u8; 32]) -> Result<Value, Failure> {
        let now = (self.clock)();
        let attempt = Attempt {
            network: self.network,
            server: self.server,
            client_nonce,
            server_nonce: random().map_err(Failure::Internal)?,
            channel: self.certificate.channel(),
            expires: now + ATTEMPT_LIFETIME,
        };
        let signature = attempt.sign_as_node(&self.key);
        let answer = Value::Map(vec![
            (Value::Uint(0), Value::Bytes(attempt.server_nonce.into())),
            (Value::Uint(1), Value::Uint(attempt.expires)),
            (
                Value::Uint(2),
                Value::Array(self.identity.iter().cloned().map(Value::Bytes).collect()),
            ),
            (Value::Uint(3), Value::Bytes(signature.into())),
        ]);
        let mut attempts = lock(&self.attempts);
        if attempts.len() >= MAX_ATTEMPTS {
            attempts.retain(|_, attempt| attempt.expires > now);
            if attempts.len() >= MAX_ATTEMPTS {
                return Err(Failure::Busy);
            }
        }
        attempts.insert(attempt.server_nonce, attempt);
        Ok(answer)
    }

    fn finish(
        &self,
        server_nonce: [u8; 32],
        player: [u8; 32],
        signature: &[u8; 64],
    ) -> Result<Value, Failure> {
        let now = (self.clock)();
        // Removed before anything else, so that an attempt counts only once.
        let attempt = lock(&self.attempts).remove(&server_nonce);
        let attempt = attempt
            .filter(|attempt| attempt.expires > now)
            .ok_or_else(|| Failure::refused("this attempt is unknown, used or too old"))?;
        if !attempt.is_signed_by_player(&player, signature) {
            return Err(Failure::refused("the signature is wrong"));
        }
        // The room is locked first, so that a ban cannot come in between.
        let mut room = lock(&self.room);
        let is_new = match lock(&self.accounts).sign_in(&player, now) {
            Ok(SignIn::New) => true,
            Ok(SignIn::Known) => false,
            Ok(SignIn::Banned(ban)) => return Err(Failure::Refused(refusal(&ban, now))),
            Err(error) => return Err(Failure::Internal(error)),
        };
        room.retain(|known| *known != player);
        if room.len() >= MAX_LISTED {
            room.remove(0);
        }
        room.push(player);
        let present = room.iter().map(|player| Value::Bytes(player.to_vec()));
        Ok(Value::Map(vec![
            (Value::Uint(0), Value::Bool(is_new)),
            (Value::Uint(1), Value::Array(present.collect())),
        ]))
    }

    /// Reads or changes the accounts. Waits for the disk.
    pub fn with_accounts<T>(&self, action: impl FnOnce(&mut Accounts) -> T) -> T {
        action(&mut lock(&self.accounts))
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
        let is_known = lock(&self.accounts).ban(player, reason, expires, now)?;
        room.retain(|present| present != player);
        Ok(is_known)
    }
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
    Busy,
    Internal(anyhow::Error),
}

impl Failure {
    fn refused(reason: &str) -> Self {
        Self::Refused(reason.into())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        match self {
            Self::Malformed => StatusCode::BAD_REQUEST.into_response(),
            Self::Refused(reason) => (StatusCode::FORBIDDEN, reason).into_response(),
            Self::Busy => StatusCode::SERVICE_UNAVAILABLE.into_response(),
            Self::Internal(error) => {
                eprintln!("a sign-in failed: {error:#}");
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        }
    }
}

/// Reads an array of byte strings.
fn read<const N: usize>(body: &[u8]) -> Result<[Vec<u8>; N], Failure> {
    let Ok(Value::Array(items)) = cbor::decode(body) else {
        return Err(Failure::Malformed);
    };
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

fn answer(value: &Value) -> Response {
    let kind = [(header::CONTENT_TYPE, "application/cbor")];
    (kind, cbor::encode(value)).into_response()
}

async fn begin(State(endpoint): State<Arc<Endpoint>>, body: Bytes) -> Result<Response, Failure> {
    let [client_nonce] = read(&body)?;
    Ok(answer(&endpoint.begin(sized(client_nonce)?)?))
}

async fn finish(State(endpoint): State<Arc<Endpoint>>, body: Bytes) -> Result<Response, Failure> {
    let [server_nonce, player, signature] = read(&body)?;
    let (server_nonce, player) = (sized(server_nonce)?, sized(player)?);
    let signature = sized(signature)?;
    // Waits for the disk.
    let task = move || endpoint.finish(server_nonce, player, &signature);
    let result = tokio::task::spawn_blocking(task).await;
    let value = result.map_err(|error| Failure::Internal(error.into()))??;
    Ok(answer(&value))
}
