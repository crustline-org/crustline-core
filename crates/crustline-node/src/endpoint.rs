//! Where players sign in: HTTPS with a certificate that nobody has to trust,
//! because the node proves with its working key that the certificate is its
//! own.
//!
//! The message formats are provisional.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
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
use crustline_core::join::{Attempt, GameCertificate, Place, game_channel};
use crustline_core::record::{Network, SubjectId};
use crustline_device::{KeyRole, PublicArea, verify_login_signature};
use crustline_net::door::Pass;
use crustline_net::hub::HubAddress;
use crustline_net::identity::LocalIdentity;
use crustline_net::random;
use crustline_net::server::{Limits, serve};
use crustline_net::tls::Certificate;
use ed25519_dalek::SigningKey;
use tokio::net::TcpListener;

use crate::accounts::{Accounts, Ban, DeviceRule, SignIn};
use crate::device::{self, DeviceCheck};
use crate::door::Door;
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
/// An enrollment carries the certificates of a chip.
const MAX_ENROLLMENT_BODY: usize = 32 * 1024;
/// Most certificates between the chip and the root of its manufacturer.
const MAX_INTERMEDIATES: usize = 8;
/// Longest nickname in characters.
const MAX_NICKNAME: usize = 24;
/// Most Hubs that players are told about.
const MAX_HUBS: usize = 16;
/// Most players that the test room shows.
const MAX_LISTED: usize = 100;

type Room = Vec<[u8; 32]>;
type Clock = Box<dyn Fn() -> u64 + Send + Sync>;
type HubSource = Box<dyn Fn() -> Vec<HubAddress> + Send + Sync>;
type CertificateSource = Box<dyn Fn() -> Option<GameCertificate> + Send + Sync>;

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
    game_certificate: OnceLock<CertificateSource>,
    /// Set if players enter the game through the node. Whoever runs the door
    /// owns it, so that its port is free as soon as it has stopped.
    door: OnceLock<Weak<Door>>,
    /// Set if only computers with a hardware chip may come in.
    devices: OnceLock<DeviceCheck>,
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
            game_certificate: OnceLock::new(),
            door: OnceLock::new(),
            devices: OnceLock::new(),
        }))
    }

    /// Where to get the Hubs that players are told about. Until then, they are
    /// told about none.
    pub fn show_hubs(&self, source: impl Fn() -> Vec<HubAddress> + Send + Sync + 'static) {
        let _ = self.hubs.set(Box::new(source));
    }

    /// Where to get the certificate of the game server. It may change while the
    /// node runs.
    pub fn show_game_certificate(
        &self,
        source: impl Fn() -> Option<GameCertificate> + Send + Sync + 'static,
    ) {
        let _ = self.game_certificate.set(Box::new(source));
    }

    /// From now on, everybody who signs in may pass this door.
    pub fn open_door(&self, door: &Arc<Door>) {
        let _ = self.door.set(Arc::downgrade(door));
    }

    /// The door, if players enter the game through the node.
    pub fn door(&self) -> Option<Arc<Door>> {
        self.door.get().and_then(Weak::upgrade)
    }

    /// From now on, only computers that pass the device check come in. Cannot
    /// be undone while the node runs.
    pub fn check_devices(&self, check: DeviceCheck) {
        let _ = self.devices.set(check);
    }

    /// Serves players until `stop` completes.
    pub async fn serve(self: Arc<Self>, listener: TcpListener, stop: impl Future<Output = ()>) {
        let certificate = self.certificate.clone();
        let router = Router::new()
            .route("/crustline/v1/join/begin", post(begin))
            .route("/crustline/v1/join/finish", post(finish))
            .route("/crustline/v1/hubs", get(hubs))
            .route("/crustline/v1/game-certificate", get(game_certificate))
            .layer(DefaultBodyLimit::max(MAX_BODY))
            .route(
                "/crustline/v1/device/begin",
                post(device_begin).layer(DefaultBodyLimit::max(MAX_ENROLLMENT_BODY)),
            )
            .route(
                "/crustline/v1/device/finish",
                post(device_finish).layer(DefaultBodyLimit::max(MAX_ENROLLMENT_BODY)),
            )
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
        // So that the player knows before answering what the server asks for.
        if self.devices.get().is_some() {
            answer.push((Value::Uint(5), Value::Bool(true)));
        }
        Ok(Value::Map(answer))
    }

    /// The computer that a sign-in comes from, if this server checks devices.
    fn device_of(&self, attempt: &Attempt, answer: &Proof) -> Result<Option<[u8; 32]>, Refused> {
        if self.devices.get().is_none() {
            return Ok(None);
        }
        let proof = answer.device.as_ref().ok_or(Refused::Device(
            "this server checks the device, and the sign-in shows none",
        ))?;
        let known = lock(&self.accounts).device_key(&proof.key);
        let (device, login_key) = known.map_err(Refused::Internal)?.ok_or(Refused::Device(
            "this device is not enrolled on this server",
        ))?;
        let signed = PublicArea::parse(&login_key, KeyRole::Login).and_then(|login_key| {
            let message = attempt.device_message(&answer.player);
            verify_login_signature(&login_key, &message, &proof.signature)
        });
        if signed.is_err() {
            return Err(Refused::Unproven("the signature of the device is wrong"));
        }
        Ok(Some(device))
    }

    fn enroll_begin(&self, request: &EnrollmentRequest) -> Result<Value, Failure> {
        let check = self.devices.get().ok_or(Failure::Refused(
            "this server does not check devices".into(),
        ))?;
        let intermediates: Vec<&[u8]> = request.intermediates.iter().map(Vec::as_slice).collect();
        let enrollment = check
            .begin(
                &request.certificate,
                &intermediates,
                &request.attestation_key,
                (self.clock)(),
            )
            .map_err(|reason| Failure::Refused(reason.into()))?;
        Ok(Value::Map(vec![
            (Value::Uint(0), Value::Bytes(enrollment.id.into())),
            (Value::Uint(1), Value::Bytes(enrollment.challenge.id_object)),
            (
                Value::Uint(2),
                Value::Bytes(enrollment.challenge.encrypted_secret),
            ),
            (Value::Uint(3), Value::Bytes(enrollment.nonce.into())),
            (Value::Uint(4), Value::Uint(enrollment.expires)),
        ]))
    }

    /// Waits for the disk.
    fn enroll_finish(&self, answer: &device::Answer<'_>) -> Result<Value, Failure> {
        let check = self.devices.get().ok_or(Failure::Refused(
            "this server does not check devices".into(),
        ))?;
        let now = (self.clock)();
        let enrolled = check
            .finish(answer, now)
            .map_err(|reason| Failure::Refused(reason.into()))?;
        lock(&self.accounts)
            .enroll_device(&enrolled.name, &enrolled.device, &enrolled.login_key, now)
            .map_err(Failure::Internal)?;
        Ok(Value::Map(vec![(
            Value::Uint(0),
            Value::Bytes(enrolled.name),
        )]))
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
        let device = self.device_of(&attempt, answer)?;
        // The room is locked first, so that a ban cannot come in between.
        let mut room = lock(&self.room);
        let signed_in = lock(&self.accounts).sign_in_from(&player, device.as_ref(), nickname, now);
        let is_new = match signed_in {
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
            Refused::Device(reason) => Failure::NoDevice(reason),
            Refused::Banned(ban) => Failure::Refused(refusal(&ban, now)),
            Refused::Internal(error) => Failure::Internal(error),
        })?;
        let is_new = visitor.is_new;
        let pass = self.door().and_then(|door| {
            let pass = self.admit_to(&door, visitor.player, now);
            // The player can still enter in another way.
            pass.inspect_err(|error| eprintln!("the door stays closed to a player: {error:#}"))
                .ok()
        });
        // While the room is locked, so that a ban finds the token.
        let issued = lock(&self.tokens).issue(visitor, now);
        let (token, expires) = issued.map_err(Failure::Internal)?;
        let present = room.iter().map(|player| Value::Bytes(player.to_vec()));
        let mut answer = vec![
            (Value::Uint(0), Value::Bool(is_new)),
            (Value::Uint(1), Value::Array(present.collect())),
            (Value::Uint(2), Value::text(&token)),
            (Value::Uint(3), Value::Uint(expires)),
        ];
        answer.extend(pass.map(|pass| (Value::Uint(4), pass.to_value())));
        Ok(Value::Map(answer))
    }

    /// Call it while the room is locked, so that a ban finds the session.
    fn admit_to(&self, door: &Door, player: [u8; 32], now: u64) -> Result<Pass> {
        let (admission, ended) = door.admit(player)?;
        let mut accounts = lock(&self.accounts);
        accounts.end_sessions(&ended)?;
        accounts.admit(&admission, now)?;
        Ok(door.pass(&admission))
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

    /// Everybody who is banned now.
    pub fn all_active_bans(&self) -> Result<Vec<Ban>> {
        let now = (self.clock)();
        lock(&self.accounts).all_active_bans(now)
    }

    /// Returns whether there was a ban to lift.
    pub fn lift_ban(&self, player: &[u8; 32]) -> Result<bool> {
        let now = (self.clock)();
        lock(&self.accounts).lift_ban(player, now)
    }

    /// As [`Self::ban`], from now on.
    pub fn ban_now(&self, player: &[u8; 32], reason: &str, expires: Option<u64>) -> Result<bool> {
        self.ban(player, reason, expires, (self.clock)())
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
            if let Some(door) = self.door() {
                let ended = door.show_out(player);
                lock(&self.accounts).end_sessions(&ended)?;
            }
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
    /// Needed on a server that checks devices.
    pub device: Option<DeviceProof>,
}

/// What the chip of the player's computer adds to a sign-in.
pub struct DeviceProof {
    /// The name of an enrolled login key.
    pub key: Vec<u8>,
    /// Its signature of [`Attempt::device_message`].
    pub signature: Vec<u8>,
}

/// A computer that asks to be enrolled.
struct EnrollmentRequest {
    certificate: Vec<u8>,
    intermediates: Vec<Vec<u8>>,
    attestation_key: Vec<u8>,
}

pub enum Refused {
    /// The reason is for people.
    Unproven(&'static str),
    /// The computer has to be enrolled first. Nothing is wrong with the
    /// player.
    Device(&'static str),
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
    /// The computer has to be enrolled before the player can sign in.
    NoDevice(&'static str),
    Internal(anyhow::Error),
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        match self {
            Self::Malformed => StatusCode::BAD_REQUEST.into_response(),
            Self::Refused(reason) => (StatusCode::FORBIDDEN, reason).into_response(),
            Self::NoDevice(reason) => (StatusCode::PRECONDITION_REQUIRED, reason).into_response(),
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

/// Nothing in it is secret: the game server shows it to everybody.
async fn game_certificate(State(endpoint): State<Arc<Endpoint>>) -> Response {
    let source = endpoint.game_certificate.get();
    match source.and_then(|source| source()) {
        Some(certificate) => answer(&certificate.to_value()),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn begin(State(endpoint): State<Arc<Endpoint>>, body: Bytes) -> Result<Response, Failure> {
    let [client_nonce] = byte_strings(read(&body)?)?;
    Ok(answer(&endpoint.begin(sized(client_nonce)?)?))
}

async fn finish(State(endpoint): State<Arc<Endpoint>>, body: Bytes) -> Result<Response, Failure> {
    // Three values, then a nickname or nothing, then what the device adds.
    let mut items = read(&body)?;
    let device = match items.len() {
        5 => match items.pop() {
            Some(Value::Array(device)) => {
                let [key, signature] = byte_strings(device)?;
                Some(DeviceProof { key, signature })
            }
            _ => return Err(Failure::Malformed),
        },
        _ => None,
    };
    let nickname = match items.len() {
        4 => items.pop(),
        _ => None,
    };
    let nickname = match nickname {
        None | Some(Value::Null) => None,
        Some(Value::Text(text)) => Some(text),
        Some(_) => return Err(Failure::Malformed),
    };
    let [server_nonce, player, signature] = byte_strings(items)?;
    let proof = Proof {
        server_nonce: sized(server_nonce)?,
        player: sized(player)?,
        signature: sized(signature)?,
        nickname,
        device,
    };
    // Waits for the disk.
    let task = move || endpoint.finish(&proof);
    let result = tokio::task::spawn_blocking(task).await;
    let value = result.map_err(|error| Failure::Internal(error.into()))??;
    Ok(answer(&value))
}

/// A computer sends the certificate of its chip, the certificates up to the
/// manufacturer's root and the attestation key it made.
async fn device_begin(
    State(endpoint): State<Arc<Endpoint>>,
    body: Bytes,
) -> Result<Response, Failure> {
    let Ok([certificate, intermediates, attestation_key]) = <[Value; 3]>::try_from(read(&body)?)
    else {
        return Err(Failure::Malformed);
    };
    let (Value::Bytes(certificate), Value::Array(intermediates), Value::Bytes(attestation_key)) =
        (certificate, intermediates, attestation_key)
    else {
        return Err(Failure::Malformed);
    };
    if intermediates.len() > MAX_INTERMEDIATES {
        return Err(Failure::Malformed);
    }
    let intermediates = intermediates.into_iter().map(|item| match item {
        Value::Bytes(bytes) => Ok(bytes),
        _ => Err(Failure::Malformed),
    });
    let request = EnrollmentRequest {
        certificate,
        intermediates: intermediates.collect::<Result<_, _>>()?,
        attestation_key,
    };
    Ok(answer(&endpoint.enroll_begin(&request)?))
}

/// The computer returns the secret that only its chip could unwrap, and the
/// login key with the chip's certification of it.
async fn device_finish(
    State(endpoint): State<Arc<Endpoint>>,
    body: Bytes,
) -> Result<Response, Failure> {
    let [id, secret, login_key, statement, signature] = byte_strings(read(&body)?)?;
    let id = sized(id)?;
    // Waits for the disk.
    let task = move || {
        endpoint.enroll_finish(&device::Answer {
            id,
            secret: &secret,
            login_key: &login_key,
            statement: &statement,
            signature: &signature,
        })
    };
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
                device: None,
            })
        };
        let oldest = begin();
        for _ in 1..MAX_ATTEMPTS {
            begin();
        }
        assert!(finish(begin()).is_ok());
        assert!(finish(oldest).is_err());
    }
    mod devices {
        use crustline_device::software::{Chip, name_of, sign};
        use crustline_device::{Challenge, ManufacturerRoots};

        use super::*;

        macro_rules! certificate {
            ($name:literal) => {
                include_bytes!(concat!(
                    "../../crustline-device/tests/vectors/certificates/",
                    $name
                ))
                .as_slice()
            };
        }

        /// After the certificates of the made-up manufacturer became valid.
        const NOW: u64 = 1_800_000_000_000;

        fn endpoint(checks_devices: bool) -> (Arc<Endpoint>, tempfile::TempDir) {
            let dir = tempfile::tempdir().unwrap();
            let (path, secret) = (dir.path().join("identity"), Entropy::new([1; 32]));
            let identity = LocalIdentity::create(&path, Network([1; 8]), &secret, NOW).unwrap();
            let endpoint =
                Endpoint::new(&identity, Accounts::in_memory().unwrap(), || NOW).unwrap();
            if checks_devices {
                let roots = ManufacturerRoots::from_der([certificate!("root.der")]).unwrap();
                endpoint.check_devices(DeviceCheck::new(roots, [7; 32]));
            }
            (endpoint, dir)
        }

        /// A chip that the made-up manufacturer has certified.
        fn certified_chip() -> Chip {
            Chip::with_endorsement_key_der(certificate!("ek.key.der")).unwrap()
        }

        fn field(answer: &Value, key: u64) -> Option<&Value> {
            let Value::Map(fields) = answer else {
                panic!("not a map");
            };
            let found = fields.iter().find(|(name, _)| *name == Value::Uint(key));
            found.map(|(_, value)| value)
        }

        fn bytes(answer: &Value, key: u64) -> Vec<u8> {
            match field(answer, key) {
                Some(Value::Bytes(bytes)) => bytes.clone(),
                _ => panic!("field {key} is not bytes"),
            }
        }

        fn request(chip: &Chip, certificate: &[u8]) -> EnrollmentRequest {
            EnrollmentRequest {
                certificate: certificate.to_vec(),
                intermediates: vec![certificate!("intermediate.der").to_vec()],
                attestation_key: chip.attestation_public(),
            }
        }

        /// What an honest computer answers to the beginning of an enrollment.
        struct Answered {
            id: [u8; 32],
            secret: Vec<u8>,
            login_key: Vec<u8>,
            statement: Vec<u8>,
            signature: Vec<u8>,
        }

        impl Answered {
            fn by(chip: &Chip, begun: &Value) -> Self {
                let challenge = Challenge {
                    id_object: bytes(begun, 1),
                    encrypted_secret: bytes(begun, 2),
                };
                let secret = chip.activate(&name_of(&chip.attestation_public()), &challenge);
                let login_key = chip.login_public();
                let (statement, signature) = chip.certify(&login_key, &bytes(begun, 3));
                Self {
                    id: bytes(begun, 0).try_into().unwrap(),
                    secret: secret.expect("the chip refused the challenge"),
                    login_key,
                    statement,
                    signature,
                }
            }

            fn send(&self, endpoint: &Endpoint) -> Result<Value, Failure> {
                endpoint.enroll_finish(&device::Answer {
                    id: self.id,
                    secret: &self.secret,
                    login_key: &self.login_key,
                    statement: &self.statement,
                    signature: &self.signature,
                })
            }
        }

        /// Enrolls the chip and returns the name of its login key.
        fn enroll(endpoint: &Endpoint, chip: &Chip) -> Vec<u8> {
            let begun = endpoint.enroll_begin(&request(chip, certificate!("ek.der")));
            let Ok(begun) = begun else {
                panic!("the enrollment was refused");
            };
            let Ok(done) = Answered::by(chip, &begun).send(endpoint) else {
                panic!("the answer of the chip was refused");
            };
            bytes(&done, 0)
        }

        /// Signs in as the player with this secret. With a chip, the sign-in
        /// names `key` and carries the chip's signature for `signs_for`.
        fn sign_in(
            endpoint: &Endpoint,
            player: u8,
            device: Option<(&Chip, &[u8], u8)>,
        ) -> Result<Value, Failure> {
            let begun = endpoint.begin([0; 32])?;
            let attempt = Attempt {
                place: Place::Node,
                network: endpoint.network,
                server: endpoint.server,
                client_nonce: [0; 32],
                server_nonce: bytes(&begun, 0).try_into().unwrap(),
                channel: endpoint.certificate.channel(),
                expires: NOW + ATTEMPT_LIFETIME,
            };
            let key_of = |player| player_key(&Entropy::new([player; 32]), endpoint.server);
            let key = key_of(player);
            let device = device.map(|(chip, name, signs_for)| {
                let signs_for = key_of(signs_for).verifying_key().to_bytes();
                DeviceProof {
                    key: name.to_vec(),
                    signature: sign(&chip.login, &attempt.device_message(&signs_for)),
                }
            });
            endpoint.finish(&Proof {
                server_nonce: attempt.server_nonce,
                player: key.verifying_key().to_bytes(),
                signature: attempt.sign_as_player(&key),
                nickname: None,
                device,
            })
        }

        fn refusal_of(result: Result<Value, Failure>) -> String {
            match result {
                Err(Failure::Refused(reason)) => reason,
                Err(Failure::NoDevice(reason)) => format!("no device: {reason}"),
                Err(Failure::Malformed) => "malformed".into(),
                Err(Failure::Internal(error)) => panic!("{error:#}"),
                Ok(_) => panic!("it was accepted"),
            }
        }

        #[test]
        fn a_player_on_an_enrolled_computer_signs_in() {
            let (endpoint, _dir) = endpoint(true);
            // The player learns at the beginning what the server asks for.
            let begun = endpoint.begin([0; 32]).ok().unwrap();
            assert_eq!(field(&begun, 5), Some(&Value::Bool(true)));

            let chip = certified_chip();
            let name = enroll(&endpoint, &chip);
            assert_eq!(name, name_of(&chip.login_public()));
            assert!(sign_in(&endpoint, 1, Some((&chip, &name, 1))).is_ok());
            // The second player of the same computer needs no new enrollment.
            assert!(sign_in(&endpoint, 2, Some((&chip, &name, 2))).is_ok());
        }

        #[test]
        fn a_server_that_does_not_check_asks_for_nothing() {
            let (endpoint, _dir) = endpoint(false);
            let begun = endpoint.begin([0; 32]).ok().unwrap();
            assert_eq!(field(&begun, 5), None);
            assert!(sign_in(&endpoint, 1, None).is_ok());
            let chip = certified_chip();
            let refused = endpoint.enroll_begin(&request(&chip, certificate!("ek.der")));
            assert_eq!(refusal_of(refused), "this server does not check devices");
        }

        #[test]
        fn nobody_signs_in_without_an_enrolled_computer() {
            let (endpoint, _dir) = endpoint(true);
            assert!(refusal_of(sign_in(&endpoint, 1, None)).starts_with("no device: "));
            // A chip that never enrolled here, with a correct signature.
            let chip = certified_chip();
            let name = name_of(&chip.login_public());
            let refused = sign_in(&endpoint, 1, Some((&chip, &name, 1)));
            assert_eq!(
                refusal_of(refused),
                "no device: this device is not enrolled on this server"
            );
            // The refused players left no trace.
            assert_eq!(
                endpoint.with_accounts(|accounts| accounts.totals(NOW).unwrap().players),
                0
            );
        }

        #[test]
        fn the_signature_of_the_chip_fits_one_player_and_one_chip() {
            let (endpoint, _dir) = endpoint(true);
            let chip = certified_chip();
            let name = enroll(&endpoint, &chip);
            // Signed for another player of the same computer.
            let refused = sign_in(&endpoint, 1, Some((&chip, &name, 2)));
            assert_eq!(refusal_of(refused), "the signature of the device is wrong");
            // Another chip names the enrolled key.
            let other = Chip::new();
            let refused = sign_in(&endpoint, 1, Some((&other, &name, 1)));
            assert_eq!(refusal_of(refused), "the signature of the device is wrong");
        }

        #[test]
        fn a_ban_keeps_out_a_new_key_on_the_same_computer() {
            let (endpoint, _dir) = endpoint(true);
            let chip = certified_chip();
            let name = enroll(&endpoint, &chip);
            assert!(sign_in(&endpoint, 1, Some((&chip, &name, 1))).is_ok());
            let banned = player_key(&Entropy::new([1; 32]), endpoint.server);
            let banned = banned.verifying_key().to_bytes();
            assert!(endpoint.ban(&banned, "cheat", None, NOW).unwrap());

            // The banned player makes a new key, and enrolls the computer again.
            let refused = sign_in(&endpoint, 2, Some((&chip, &name, 2)));
            assert_eq!(
                refusal_of(refused),
                "you are banned from this server: cheat"
            );
            let chip = certified_chip();
            let name = enroll(&endpoint, &chip);
            let refused = sign_in(&endpoint, 3, Some((&chip, &name, 3)));
            assert_eq!(
                refusal_of(refused),
                "you are banned from this server: cheat"
            );
        }

        #[test]
        fn a_chip_without_a_trusted_manufacturer_is_not_enrolled() {
            let (endpoint, _dir) = endpoint(true);
            let chip = Chip::new();
            for certificate in [
                certificate!("software.der"),
                certificate!("ek-of-other-maker.der"),
            ] {
                let refused = endpoint.enroll_begin(&request(&chip, certificate));
                assert_eq!(
                    refusal_of(refused),
                    "the chip is not certified by a manufacturer this server trusts"
                );
            }
        }

        #[test]
        fn a_stolen_certificate_does_not_enroll_another_chip() {
            let (endpoint, _dir) = endpoint(true);
            // A software chip shows the certificate of a real one. It cannot
            // unwrap the secret, so it guesses.
            let thief = Chip::new();
            let begun = endpoint.enroll_begin(&request(&thief, certificate!("ek.der")));
            let begun = begun.ok().unwrap();
            let challenge = Challenge {
                id_object: bytes(&begun, 1),
                encrypted_secret: bytes(&begun, 2),
            };
            assert_eq!(
                thief.activate(&name_of(&thief.attestation_public()), &challenge),
                None
            );
            let login_key = thief.login_public();
            let (statement, signature) = thief.certify(&login_key, &bytes(&begun, 3));
            let guess = Answered {
                id: bytes(&begun, 0).try_into().unwrap(),
                secret: vec![0; 32],
                login_key,
                statement,
                signature,
            };
            assert_eq!(
                refusal_of(guess.send(&endpoint)),
                "the chip did not return the secret"
            );
        }

        #[test]
        fn the_login_key_has_to_be_certified_by_the_enrolled_chip() {
            let (endpoint, _dir) = endpoint(true);
            let chip = certified_chip();
            let begun = endpoint.enroll_begin(&request(&chip, certificate!("ek.der")));
            let mut answered = Answered::by(&chip, &begun.ok().unwrap());
            // The login key of a software chip, certified by that chip.
            let other = Chip::new();
            answered.login_key = other.login_public();
            (answered.statement, answered.signature) = other.certify(&answered.login_key, &[0; 32]);
            assert_eq!(
                refusal_of(answered.send(&endpoint)),
                "the chip did not certify the login key"
            );
        }

        #[test]
        fn an_enrollment_gets_one_answer() {
            let (endpoint, _dir) = endpoint(true);
            let chip = certified_chip();
            let begun = endpoint.enroll_begin(&request(&chip, certificate!("ek.der")));
            let answered = Answered::by(&chip, &begun.ok().unwrap());
            assert!(answered.send(&endpoint).is_ok());
            assert_eq!(
                refusal_of(answered.send(&endpoint)),
                "this enrollment is unknown, used or too old"
            );
        }

        #[tokio::test]
        async fn an_enrollment_is_read_from_its_requests() {
            let (endpoint, _dir) = endpoint(true);
            let chip = certified_chip();
            let body = cbor::encode(&Value::Array(vec![
                Value::Bytes(certificate!("ek.der").to_vec()),
                Value::Array(vec![Value::Bytes(
                    certificate!("intermediate.der").to_vec(),
                )]),
                Value::Bytes(chip.attestation_public()),
            ]));
            let response = device_begin(State(endpoint.clone()), body.into()).await;
            let response = response.ok().unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let answered = Answered::by(&chip, &cbor::decode(&body).unwrap());
            let fields = [
                answered.id.to_vec(),
                answered.secret,
                answered.login_key,
                answered.statement,
                answered.signature,
            ];
            let body = cbor::encode(&Value::Array(fields.map(Value::Bytes).into()));
            let response = device_finish(State(endpoint.clone()), body.into()).await;
            assert_eq!(response.ok().unwrap().status(), StatusCode::OK);

            // Requests of another shape are refused as such.
            for body in [Value::Array(vec![]), Value::Uint(1)] {
                let body = cbor::encode(&body);
                let refused = device_begin(State(endpoint.clone()), body.clone().into()).await;
                assert!(matches!(refused, Err(Failure::Malformed)));
                let refused = device_finish(State(endpoint.clone()), body.into()).await;
                assert!(matches!(refused, Err(Failure::Malformed)));
            }
        }
    }
}
