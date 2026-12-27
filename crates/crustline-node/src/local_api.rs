//! The local API: how a game server, or an adapter inside it, talks to the
//! node. It is HTTP with JSON on an address of this machine, so that almost
//! any engine can use it without native code.
//!
//! [The documentation](https://github.com/crustline-org/crustline-core/blob/main/docs/local-api.md)
//! describes every request. No answer contains a key.

use std::net::SocketAddr;
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use crustline_core::compat::Descriptor;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::adapters::{Adapters, Right};
use crate::endpoint::{Endpoint, Proof, Refused};
use crate::events::{BanNotice, News};
use crate::panel::MAX_REASON;
use crate::status::Told;
use crate::tokens::{Redeemed, Visitor};
use crustline_net::loopback::{bearer, local_host};

/// Grows when something is added. Nothing is removed within `/local/v1`.
const LEVEL: u32 = 2;
const MAX_BODY: usize = 128 * 1024;
/// Most players in one question about bans.
const MAX_CHECKED: usize = 1000;
/// Longest wait for an event, in seconds. Shorter than the patience of most
/// HTTP clients.
const MAX_WAIT: u64 = 25;
/// Of the secret that names a connection of the game, in bytes.
const BINDING: RangeInclusive<usize> = 16..=1024;
const MAX_NAME: usize = 128;
const MAX_PLAYERS: u64 = 100_000;

pub struct LocalApi {
    pub endpoint: Arc<Endpoint>,
    pub game: String,
    pub adapters: watch::Receiver<Adapters>,
    /// Where the game's word about itself goes.
    pub told: watch::Sender<Option<Told>>,
}

struct Shared {
    api: LocalApi,
    /// Closed when the node stops, so that no question waits any longer.
    stopping: watch::Receiver<()>,
}

type Api = State<Arc<Shared>>;

impl LocalApi {
    /// Waits for the first adapter, then serves until `stop` completes.
    pub async fn run(mut self, address: SocketAddr, stop: impl Future<Output = ()>) -> Result<()> {
        tokio::pin!(stop);
        tokio::select! {
            () = &mut stop => return Ok(()),
            result = self.adapters.wait_for(|adapters| !adapters.is_empty()) => {
                result?;
            }
        }
        ensure!(
            address.ip().is_loopback(),
            "{address} is not an address within this machine"
        );
        let listener = TcpListener::bind(address)
            .await
            .with_context(|| format!("cannot listen on {address}"))?;
        println!("Local API: http://{}", listener.local_addr()?);
        self.serve(listener, stop).await
    }

    /// Serves until `stop` completes.
    pub async fn serve(self, listener: TcpListener, stop: impl Future<Output = ()>) -> Result<()> {
        let (stopping, stopped) = watch::channel(());
        let shared = Shared {
            api: self,
            stopping: stopped.clone(),
        };
        let server = axum::serve(listener, router(Arc::new(shared)))
            .with_graceful_shutdown(closed(stopped))
            .into_future();
        tokio::pin!(server);
        tokio::select! {
            result = &mut server => return Ok(result?),
            () = stop => drop(stopping),
        }
        Ok(server.await?)
    }
}

/// Completes when the sender is gone.
async fn closed(mut stopping: watch::Receiver<()>) {
    while stopping.changed().await.is_ok() {}
}

fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/local/v1/info", get(info))
        .route("/local/v1/status", put(status))
        .route("/local/v1/token/verify", post(verify_token))
        .route("/local/v1/auth/begin", post(begin_auth))
        .route("/local/v1/auth/finish", post(finish_auth))
        .route("/local/v1/session/end", post(end_session))
        .route("/local/v1/players/check", post(check_players))
        .route("/local/v1/events", get(events))
        .route("/local/v1/door/players", get(door_players))
        .route("/local/v1/bans", get(bans))
        .route("/local/v1/bans/add", post(add_ban))
        .route("/local/v1/bans/lift", post(lift_ban))
        .fallback(async || Failure::Unknown)
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(from_fn(no_browsers))
        .with_state(shared)
}

/// Games send no `Origin`. Browsers do, for requests that a website causes.
async fn no_browsers(request: Request, next: Next) -> Response {
    let headers = request.headers();
    let is_welcome = local_host(headers).is_some() && !headers.contains_key(header::ORIGIN);
    let mut response = if is_welcome {
        next.run(request).await
    } else {
        Failure::Forbidden("this address is not allowed").into_response()
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

impl Shared {
    /// Refuses a request without a valid token, or without the right if one is
    /// needed.
    fn authorize(&self, headers: &HeaderMap, right: Option<Right>) -> Result<(), Failure> {
        let adapters = self.api.adapters.borrow();
        let adapter = bearer(headers).and_then(|token| adapters.find(token));
        let adapter = adapter.ok_or(Failure::NoAccess)?;
        match right {
            Some(right) if !adapter.rights.contains(&right) => Err(Failure::MissingRight(right)),
            _ => Ok(()),
        }
    }
}

enum Failure {
    NoAccess,
    MissingRight(Right),
    Forbidden(&'static str),
    Malformed(String),
    Unknown,
    UnknownPlayer,
    TokenInvalid,
    Unproven(&'static str),
    Banned(BanNotice),
    Internal(anyhow::Error),
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let (status, error, message) = match self {
            Self::NoAccess => (
                StatusCode::UNAUTHORIZED,
                "no_access",
                "the token of the adapter is missing or unknown".into(),
            ),
            Self::MissingRight(right) => (
                StatusCode::FORBIDDEN,
                "missing_right",
                format!("this adapter needs the right {:?}", right.name()),
            ),
            Self::Forbidden(message) => (StatusCode::FORBIDDEN, "forbidden", message.into()),
            Self::Malformed(message) => (StatusCode::BAD_REQUEST, "malformed", message),
            Self::Unknown => (
                StatusCode::NOT_FOUND,
                "unknown_method",
                "this version of crustd does not have this method".into(),
            ),
            Self::UnknownPlayer => (
                StatusCode::NOT_FOUND,
                "unknown_player",
                "this player has never signed in here".into(),
            ),
            Self::TokenInvalid => (
                StatusCode::FORBIDDEN,
                "token_invalid",
                "the token is unknown, used or too old".into(),
            ),
            Self::Unproven(message) => (StatusCode::FORBIDDEN, "unproven", message.into()),
            Self::Banned(BanNotice {
                reason, expires, ..
            }) => {
                let body = json!({
                    "error": "banned",
                    "message": "the player is banned from this server",
                    "reason": reason,
                    "expires": expires,
                });
                return (StatusCode::FORBIDDEN, Json(body)).into_response();
            }
            Self::Internal(error) => {
                eprintln!("the local API failed: {error:#}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "the node failed; its log says why".into(),
                )
            }
        };
        let body = json!({ "error": error, "message": message });
        (status, Json(body)).into_response()
    }
}

impl From<JsonRejection> for Failure {
    fn from(rejection: JsonRejection) -> Self {
        Self::Malformed(rejection.body_text())
    }
}

impl From<QueryRejection> for Failure {
    fn from(rejection: QueryRejection) -> Self {
        Self::Malformed(rejection.body_text())
    }
}

type Body<T> = Result<Json<T>, JsonRejection>;
type Answer<T = Value> = Result<Json<T>, Failure>;

fn done() -> Answer {
    Ok(Json(json!({})))
}

async fn info(State(shared): Api, headers: HeaderMap) -> Answer {
    shared.authorize(&headers, None)?;
    let endpoint = &shared.api.endpoint;
    Ok(Json(json!({
        "api": LEVEL,
        "server_id": hex::encode(endpoint.server().0),
        "network": hex::encode(endpoint.network().0),
        "game": shared.api.game,
    })))
}

#[derive(Deserialize)]
struct NewStatus {
    name: Option<String>,
    players: u64,
    max_players: u64,
    /// Players who wait for a free place.
    #[serde(default)]
    queue: u64,
    compat: Option<Descriptor>,
}

async fn status(State(shared): Api, headers: HeaderMap, body: Body<NewStatus>) -> Answer {
    shared.authorize(&headers, Some(Right::Status))?;
    let Json(new) = body?;
    let name = new.name.map(|name| name.trim().to_owned());
    let is_line = |name: &String| {
        !name.is_empty() && name.chars().count() <= MAX_NAME && !name.contains(char::is_control)
    };
    if !name.as_ref().is_none_or(is_line) {
        return Err(Failure::Malformed(format!(
            "the name must be one line of at most {MAX_NAME} characters"
        )));
    }
    if [new.players, new.max_players, new.queue]
        .iter()
        .any(|count| *count > MAX_PLAYERS)
    {
        return Err(Failure::Malformed(format!(
            "at most {MAX_PLAYERS} players are possible"
        )));
    }
    if let Some(Err(message)) = new.compat.as_ref().map(Descriptor::check) {
        return Err(Failure::Malformed(message.into()));
    }
    shared.api.endpoint.set_compat(new.compat.clone());
    shared.api.told.send_replace(Some(Told {
        name,
        players: new.players,
        max_players: new.max_players,
        queue: new.queue,
        compat: new.compat,
        at: Instant::now(),
    }));
    done()
}

#[derive(Deserialize)]
struct Token {
    token: String,
}

#[derive(Serialize)]
struct Welcome {
    player: String,
    nickname: Option<String>,
    is_new: bool,
}

impl From<Visitor> for Welcome {
    fn from(visitor: Visitor) -> Self {
        Self {
            player: hex::encode(visitor.player),
            nickname: visitor.nickname,
            is_new: visitor.is_new,
        }
    }
}

/// Never waits for the disk, because games call this while everything else in
/// them stands still.
async fn verify_token(
    State(shared): Api,
    headers: HeaderMap,
    body: Body<Token>,
) -> Answer<Welcome> {
    shared.authorize(&headers, Some(Right::Auth))?;
    let Json(Token { token }) = body?;
    match shared.api.endpoint.redeem(&token) {
        Redeemed::Welcome(visitor) => Ok(Json(visitor.into())),
        Redeemed::Banned(ban) => Err(Failure::Banned((&ban).into())),
        Redeemed::Invalid => Err(Failure::TokenInvalid),
    }
}

#[derive(Deserialize)]
struct Hello {
    client_nonce: String,
    binding: String,
}

/// The game passes the answer to the player over the connection that `binding`
/// names.
async fn begin_auth(State(shared): Api, headers: HeaderMap, body: Body<Hello>) -> Answer {
    shared.authorize(&headers, Some(Right::Auth))?;
    let Json(hello) = body?;
    let nonce = parse("client_nonce", &hello.client_nonce)?;
    let binding = hex::decode(&hello.binding).ok();
    let binding = binding
        .filter(|binding| BINDING.contains(&binding.len()))
        .ok_or_else(|| Failure::Malformed("binding has 16 to 1024 bytes in hexadecimal".into()))?;
    let challenge = shared.api.endpoint.begin_in_game(nonce, &binding);
    let challenge = challenge.map_err(Failure::Internal)?;
    let identity: Vec<_> = challenge.identity.iter().map(hex::encode).collect();
    Ok(Json(json!({
        "server_nonce": hex::encode(challenge.server_nonce),
        "expires": challenge.expires,
        "identity": identity,
        "signature": hex::encode(challenge.signature),
    })))
}

#[derive(Deserialize)]
struct ProofText {
    server_nonce: String,
    player: String,
    signature: String,
    nickname: Option<String>,
}

async fn finish_auth(
    State(shared): Api,
    headers: HeaderMap,
    body: Body<ProofText>,
) -> Answer<Welcome> {
    shared.authorize(&headers, Some(Right::Auth))?;
    let Json(proof) = body?;
    let proof = Proof {
        server_nonce: parse("server_nonce", &proof.server_nonce)?,
        player: parse("player", &proof.player)?,
        signature: parse("signature", &proof.signature)?,
        nickname: proof.nickname,
        // The game does not pass on what the chip signed yet.
        device: None,
    };
    let task = move || shared.api.endpoint.finish_in_game(&proof);
    match blocking(task).await? {
        Ok(visitor) => Ok(Json(visitor.into())),
        Err(Refused::Unproven(reason) | Refused::Device(reason)) => Err(Failure::Unproven(reason)),
        Err(Refused::Banned(ban)) => Err(Failure::Banned((&ban).into())),
        Err(Refused::Internal(error)) => Err(Failure::Internal(error)),
    }
}

#[derive(Deserialize)]
struct Leaving {
    player: String,
}

async fn end_session(State(shared): Api, headers: HeaderMap, body: Body<Leaving>) -> Answer {
    shared.authorize(&headers, Some(Right::Auth))?;
    let Json(Leaving { player }) = body?;
    let player = parse("player", &player)?;
    let task = move || shared.api.endpoint.leave(&player);
    blocking(task).await?;
    done()
}

#[derive(Deserialize)]
struct Present {
    players: Vec<String>,
}

async fn check_players(State(shared): Api, headers: HeaderMap, body: Body<Present>) -> Answer {
    shared.authorize(&headers, Some(Right::Auth))?;
    let Json(Present { players }) = body?;
    if players.len() > MAX_CHECKED {
        return Err(Failure::Malformed(format!(
            "at most {MAX_CHECKED} players can be checked at once"
        )));
    }
    let players = players.iter().map(|player| parse("player", player));
    let players = players.collect::<Result<Vec<_>, _>>()?;
    let task = move || shared.api.endpoint.active_bans(&players);
    let bans = blocking(task).await?.map_err(Failure::Internal)?;
    let banned: Vec<_> = bans.iter().map(BanNotice::from).collect();
    Ok(Json(json!({ "banned": banned })))
}

#[derive(Deserialize)]
struct Since {
    after: Option<String>,
    /// In seconds.
    #[serde(default)]
    wait: u64,
}

async fn events(
    State(shared): Api,
    headers: HeaderMap,
    query: Result<Query<Since>, QueryRejection>,
) -> Answer<News> {
    shared.authorize(&headers, Some(Right::Events))?;
    let Query(Since { after, wait }) = query?;
    let events = shared.api.endpoint.events();
    if let Some(cursor) = &after {
        let patience = Duration::from_secs(wait.min(MAX_WAIT));
        tokio::select! {
            news = events.wait_since(cursor) => return Ok(Json(news)),
            () = tokio::time::sleep(patience) => {}
            () = closed(shared.stopping.clone()) => {}
        }
    }
    Ok(Json(events.since(after.as_deref())))
}

/// Players who have entered the game through the door, as the game sees them.
async fn door_players(State(shared): Api, headers: HeaderMap) -> Answer {
    shared.authorize(&headers, Some(Right::Bans))?;
    let door = shared.api.endpoint.door();
    let visitors = door.map(|door| door.visitors()).unwrap_or_default();
    let players = visitors.iter().map(|visitor| {
        json!({
            "player": hex::encode(visitor.player),
            "address": visitor.address,
        })
    });
    Ok(Json(json!({ "players": players.collect::<Vec<_>>() })))
}

async fn bans(State(shared): Api, headers: HeaderMap) -> Answer {
    shared.authorize(&headers, Some(Right::Bans))?;
    let task = move || shared.api.endpoint.all_active_bans();
    let bans = blocking(task).await?.map_err(Failure::Internal)?;
    let bans: Vec<_> = bans.iter().map(BanNotice::from).collect();
    Ok(Json(json!({ "bans": bans })))
}

#[derive(Deserialize)]
struct NewBan {
    player: String,
    #[serde(default)]
    reason: String,
    /// Unix milliseconds.
    expires: Option<u64>,
}

/// Replaces an earlier ban of the player.
async fn add_ban(State(shared): Api, headers: HeaderMap, body: Body<NewBan>) -> Answer {
    shared.authorize(&headers, Some(Right::Bans))?;
    let Json(NewBan {
        player,
        reason,
        expires,
    }) = body?;
    let player = parse("player", &player)?;
    if reason.chars().count() > MAX_REASON || reason.contains(char::is_control) {
        return Err(Failure::Malformed(format!(
            "the reason must be one line of at most {MAX_REASON} characters"
        )));
    }
    if expires.is_some_and(|expires| i64::try_from(expires).is_err()) {
        return Err(Failure::Malformed("expires is too large".into()));
    }
    let task = move || shared.api.endpoint.ban_now(&player, &reason, expires);
    if blocking(task).await?.map_err(Failure::Internal)? {
        done()
    } else {
        Err(Failure::UnknownPlayer)
    }
}

#[derive(Deserialize)]
struct Pardon {
    player: String,
}

/// Any ban, whoever has made it.
async fn lift_ban(State(shared): Api, headers: HeaderMap, body: Body<Pardon>) -> Answer {
    shared.authorize(&headers, Some(Right::Bans))?;
    let Json(Pardon { player }) = body?;
    let player = parse("player", &player)?;
    let task = move || shared.api.endpoint.lift_ban(&player);
    let lifted = blocking(task).await?.map_err(Failure::Internal)?;
    Ok(Json(json!({ "lifted": lifted })))
}

fn parse<const N: usize>(field: &str, text: &str) -> Result<[u8; N], Failure> {
    let mut bytes = [0; N];
    hex::decode_to_slice(text, &mut bytes)
        .map_err(|_| Failure::Malformed(format!("{field} has {} hexadecimal digits", 2 * N)))?;
    Ok(bytes)
}

async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Failure> {
    let result = tokio::task::spawn_blocking(task).await;
    result.map_err(|error| Failure::Internal(error.into()))
}
