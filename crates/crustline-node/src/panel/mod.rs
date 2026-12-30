//! The owner panel: a web page for the owner of the server.
//!
//! It is served only within the machine. The owner opens it with a one-time
//! link that `crustd panel` prints. It never shows or accepts secret keys.
//!
//! - [`access`] decides who is the owner.
//! - [`card`] changes what players see of the server.
//! - [`config`] changes the settings.
//! - [`report`] describes the state of the node.
//! - [`updates`] shows new versions and when they are installed.

pub mod access;
mod assets;
pub mod card;
pub mod config;
pub mod report;
pub mod updates;

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, ensure};
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;

use crate::accounts::Accounts;
use crate::endpoint::Endpoint;
use crate::hub_state::HubBoard;
use crate::remote::Remote;
use access::{Access, AccessFile};
use card::Card;
use config::{Config, Form, Refusal};
use crustline_net::loopback::{bearer, local_host};
use report::{BanView, Overview, PlayerView, Server};
use updates::{Choice, Updates};

const MAX_BODY: usize = 4096;
const PAGE: usize = 50;
pub(crate) const MAX_REASON: usize = 200;
const DAY: u64 = 24 * 60 * 60_000;
/// Longest ban with an end. Longer ones may as well have none.
const MAX_DAYS: u64 = 3650;

type Clock = Box<dyn Fn() -> u64 + Send + Sync>;

pub struct Panel {
    server: Server,
    hubs: Arc<HubBoard>,
    endpoint: Arc<Endpoint>,
    access: Arc<Access>,
    config: Option<Config>,
    remote: Option<Arc<Remote>>,
    clock: Clock,
    started: u64,
}

impl Panel {
    pub fn new(
        server: Server,
        hubs: Arc<HubBoard>,
        endpoint: Arc<Endpoint>,
        access: Arc<Access>,
        clock: impl Fn() -> u64 + Send + Sync + 'static,
    ) -> Self {
        Self {
            server,
            hubs,
            endpoint,
            access,
            config: None,
            remote: None,
            started: clock(),
            clock: Box::new(clock),
        }
    }

    /// Lets the owner change the settings.
    pub fn with_config(self, config: Config) -> Self {
        Self {
            config: Some(config),
            ..self
        }
    }

    /// Lets the owner ask for a link to the panel on another machine.
    pub fn with_remote(self, remote: Arc<Remote>) -> Self {
        Self {
            remote: Some(remote),
            ..self
        }
    }

    /// What a panel on another machine may ask for. Its requests come over the
    /// link that the node has opened, so there is no session here. The
    /// settings are not among it: they could make the node contact any address.
    pub fn remote_router(self: Arc<Self>) -> Router {
        Router::new()
            .route("/api/overview", get(overview))
            .route("/api/players", get(players))
            .route("/api/bans", get(bans).post(ban))
            .route("/api/bans/{player}", delete(lift_ban))
            .route("/api/updates", get(updates).put(choose_updates))
            .layer(DefaultBodyLimit::max(MAX_BODY))
            .merge(
                Router::new()
                    .route("/api/card", get(show_card).put(change_card))
                    .layer(DefaultBodyLimit::max(card::MAX_BODY)),
            )
            .with_state(self)
    }

    /// A new one-time link for the owner.
    pub fn link(&self, address: SocketAddr) -> Result<String> {
        let code = self.access.new_code((self.clock)())?;
        Ok(access::link(address, &code))
    }

    /// Serves the panel until `stop` completes. As long as `file` exists,
    /// `crustd panel` can ask for links.
    pub async fn serve(
        self: Arc<Self>,
        listener: TcpListener,
        file: &Path,
        stop: impl Future<Output = ()> + Send + 'static,
    ) -> Result<()> {
        let address = listener.local_addr()?;
        ensure!(
            address.ip().is_loopback(),
            "the panel is available only within this machine"
        );
        let _file = AccessFile::create(file, address, self.access.secret())?;
        // Browsers keep connections open. Without this, they would continue to
        // show the state of a node that has stopped.
        axum::serve(listener, self.router())
            .with_graceful_shutdown(stop)
            .await?;
        Ok(())
    }

    pub fn router(self: Arc<Self>) -> Router {
        let owner_only = Router::new()
            .route("/api/overview", get(overview))
            .route("/api/players", get(players))
            .route("/api/bans", get(bans).post(ban))
            .route("/api/bans/{player}", delete(lift_ban))
            .route("/api/settings", get(settings).put(change_settings))
            .route("/api/updates", get(updates).put(choose_updates))
            .route("/api/session", delete(sign_out))
            .route_layer(from_fn_with_state(self.clone(), require_session));
        Router::new()
            .route("/api/code", post(new_code))
            .route("/api/remote-link", post(remote_link))
            .route("/api/session", post(sign_in))
            .merge(owner_only)
            .merge(assets::router())
            .layer(DefaultBodyLimit::max(MAX_BODY))
            .layer(from_fn(only_this_page))
            .with_state(self)
    }

    /// Runs a query without holding up other requests.
    async fn with_accounts<T: Send + 'static>(
        self: Arc<Self>,
        action: impl FnOnce(&mut Accounts, u64) -> Result<T> + Send + 'static,
    ) -> Result<T, Failure> {
        let now = (self.clock)();
        let task = move || {
            self.endpoint
                .with_accounts(|accounts| action(accounts, now))
        };
        blocking(task).await
    }

    /// Works with the settings file, if there is one.
    async fn with_settings<T: Send + 'static>(
        self: Arc<Self>,
        action: impl FnOnce(&Config) -> Result<T, Refusal> + Send + 'static,
    ) -> Result<T, Failure> {
        let task = move || {
            Ok(match &self.config {
                Some(config) => action(config).map_err(Failure::from),
                None => Err(NOT_INSTALLED),
            })
        };
        blocking(task).await?
    }
}

async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T, Failure> {
    let result = tokio::task::spawn_blocking(task).await;
    result
        .map_err(|error| Failure::Internal(error.into()))?
        .map_err(Failure::Internal)
}

enum Failure {
    SignedOut,
    Invalid(String),
    Unknown(&'static str),
    Outdated,
    Internal(anyhow::Error),
}

#[derive(Serialize)]
struct Explanation {
    error: String,
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let (status, error) = match self {
            Self::SignedOut => (StatusCode::UNAUTHORIZED, "sign in with a new link".into()),
            Self::Invalid(error) => (StatusCode::BAD_REQUEST, error),
            Self::Unknown(error) => (StatusCode::NOT_FOUND, error.into()),
            Self::Outdated => (
                StatusCode::CONFLICT,
                "The settings have changed since you opened this page. Reload it.".into(),
            ),
            Self::Internal(error) => {
                eprintln!("the panel failed: {error:#}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "the node failed; its log says why".into(),
                )
            }
        };
        (status, Json(Explanation { error })).into_response()
    }
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Invalid(reason) => Self::Invalid(reason),
            Refusal::Outdated => Self::Outdated,
            Refusal::Internal(error) => Self::Internal(error),
        }
    }
}

impl From<JsonRejection> for Failure {
    fn from(_: JsonRejection) -> Self {
        Self::Invalid("the request is malformed".into())
    }
}

/// Refuses requests that another website could cause, also one whose name
/// was made to point to this machine. The port may differ from the one the
/// panel listens on, because an SSH tunnel can end at another.
async fn only_this_page(request: Request, next: Next) -> Response {
    let mut response = if is_from_this_page(request.headers()) {
        next.run(request).await
    } else {
        (StatusCode::FORBIDDEN, "this address is not allowed").into_response()
    };
    let headers = response.headers_mut();
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
             font-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; \
             frame-ancestors 'none'",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CACHE_CONTROL, "no-store"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

fn is_from_this_page(headers: &HeaderMap) -> bool {
    let Some(host) = local_host(headers) else {
        return false;
    };
    let origin = headers.get(header::ORIGIN);
    origin.is_none_or(|origin| origin.as_bytes() == format!("http://{host}").as_bytes())
}

async fn require_session(
    State(panel): State<Arc<Panel>>,
    request: Request,
    next: Next,
) -> Result<Response, Failure> {
    let now = (panel.clock)();
    let session = bearer(request.headers()).ok_or(Failure::SignedOut)?;
    if !panel.access.is_session(session, now) {
        return Err(Failure::SignedOut);
    }
    Ok(next.run(request).await)
}

/// For `crustd panel`, which proves that it can read the access file.
async fn new_code(
    State(panel): State<Arc<Panel>>,
    headers: HeaderMap,
) -> Result<Json<access::Code>, Failure> {
    let secret = bearer(&headers).ok_or(Failure::SignedOut)?;
    if !panel.access.is_secret(secret) {
        return Err(Failure::SignedOut);
    }
    let code = panel.access.new_code((panel.clock)());
    code.map(|code| Json(access::Code { code }))
        .map_err(Failure::Internal)
}

/// For `crustd panel --remote`.
async fn remote_link(
    State(panel): State<Arc<Panel>>,
    headers: HeaderMap,
) -> Result<Json<access::Link>, Failure> {
    let secret = bearer(&headers).ok_or(Failure::SignedOut)?;
    if !panel.access.is_secret(secret) {
        return Err(Failure::SignedOut);
    }
    let remote = panel.remote.as_ref();
    let remote = remote.ok_or(Failure::Unknown(
        "there is no [remote_panel] in the settings",
    ))?;
    let link = remote.link().await.map_err(Failure::Internal)?;
    Ok(Json(access::Link { link }))
}

#[derive(Serialize)]
struct Session {
    session: String,
}

async fn sign_in(
    State(panel): State<Arc<Panel>>,
    body: Result<Json<access::Code>, JsonRejection>,
) -> Result<Json<Session>, Failure> {
    let Json(access::Code { code }) = body?;
    let session = panel.access.redeem(&code, (panel.clock)());
    match session.map_err(Failure::Internal)? {
        Some(session) => Ok(Json(Session { session })),
        None => Err(Failure::SignedOut),
    }
}

async fn sign_out(State(panel): State<Arc<Panel>>, headers: HeaderMap) -> StatusCode {
    if let Some(session) = bearer(&headers) {
        panel.access.end(session);
    }
    StatusCode::NO_CONTENT
}

async fn overview(State(panel): State<Arc<Panel>>) -> Result<Json<Overview>, Failure> {
    let totals = panel
        .clone()
        .with_accounts(|accounts, now| accounts.totals(now));
    let totals = totals.await?;
    let now = (panel.clock)();
    let look = panel.clone();
    let updates = blocking(move || {
        let updates = look
            .config
            .as_ref()
            .map(|config| Updates::load(&config.home));
        Ok(updates::check(updates.unwrap_or(Ok(None)), now))
    });
    let updates = updates.await?;
    let hubs = panel.hubs.hubs();
    Ok(Json(Overview::new(
        &panel.server,
        &hubs,
        totals,
        updates,
        panel.started,
        now,
    )))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Listing {
    /// First digits of the key of a player, or a part of the nickname.
    find: String,
    page: usize,
}

#[derive(Serialize)]
struct Page<T> {
    items: Vec<T>,
    has_more: bool,
}

/// Takes one more item than a page has, to see whether there are others.
fn page<T, V>(mut items: Vec<T>, view: impl FnMut(T) -> V) -> Page<V> {
    let has_more = items.len() > PAGE;
    items.truncate(PAGE);
    Page {
        items: items.into_iter().map(view).collect(),
        has_more,
    }
}

async fn players(
    State(panel): State<Arc<Panel>>,
    Query(listing): Query<Listing>,
) -> Result<Json<Page<PlayerView>>, Failure> {
    let visitors = panel.endpoint.door().map(|door| door.visitors());
    let visitors = visitors.into_iter().flatten();
    let inside: BTreeSet<_> = visitors.map(|visitor| visitor.player).collect();
    let query = move |accounts: &mut Accounts, now| {
        let offset = listing.page.saturating_mul(PAGE);
        let mut found = Vec::new();
        for account in accounts.players(&listing.find, PAGE + 1, offset)? {
            let ban = accounts.active_ban(&account.player, now)?;
            found.push((account, ban));
        }
        Ok(page(found, |(account, ban)| {
            let is_inside = inside.contains(&account.player);
            PlayerView::new(&account, ban.as_ref(), is_inside, now)
        }))
    };
    panel.with_accounts(query).await.map(Json)
}

#[derive(Serialize)]
struct NamedBan {
    nickname: Option<String>,
    #[serde(flatten)]
    ban: BanView,
}

async fn bans(
    State(panel): State<Arc<Panel>>,
    Query(listing): Query<Listing>,
) -> Result<Json<Page<NamedBan>>, Failure> {
    let query = move |accounts: &mut Accounts, now| {
        let found = accounts.bans(PAGE + 1, listing.page.saturating_mul(PAGE))?;
        let mut named = Vec::new();
        for ban in found {
            let nickname = accounts.nickname(&ban.player)?;
            named.push((ban, nickname));
        }
        Ok(page(named, |(ban, nickname)| NamedBan {
            nickname,
            ban: BanView::new(&ban, now),
        }))
    };
    panel.with_accounts(query).await.map(Json)
}

#[derive(Deserialize)]
struct NewBan {
    player: String,
    reason: String,
    /// `None` for a ban without an end.
    days: Option<u64>,
}

async fn ban(
    State(panel): State<Arc<Panel>>,
    body: Result<Json<NewBan>, JsonRejection>,
) -> Result<StatusCode, Failure> {
    let Json(NewBan {
        player,
        reason,
        days,
    }) = body?;
    let player = parse_player(&player)?;
    let reason = reason.trim().to_owned();
    if reason.chars().count() > MAX_REASON || reason.chars().any(char::is_control) {
        return Err(Failure::Invalid(
            "the reason must be one line of at most 200 characters".into(),
        ));
    }
    if days.is_some_and(|days| !(1..=MAX_DAYS).contains(&days)) {
        return Err(Failure::Invalid(
            "a ban lasts between 1 and 3650 days".into(),
        ));
    }
    let now = (panel.clock)();
    let expires = days.map(|days| now + days * DAY);
    let task = move || panel.endpoint.ban(&player, &reason, expires, now);
    if blocking(task).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Failure::Unknown("this player has never signed in here"))
    }
}

async fn lift_ban(
    State(panel): State<Arc<Panel>>,
    axum::extract::Path(player): axum::extract::Path<String>,
) -> Result<StatusCode, Failure> {
    let player = parse_player(&player)?;
    let lift = move |accounts: &mut Accounts, now| accounts.lift_ban(&player, now);
    if panel.with_accounts(lift).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Failure::Unknown("this player is not banned"))
    }
}

const NOT_INSTALLED: Failure =
    Failure::Unknown("this node was started with options, so there is no settings file");

async fn settings(State(panel): State<Arc<Panel>>) -> Result<Json<Form>, Failure> {
    let read = |config: &Config| Ok(config.read()?);
    panel.with_settings(read).await.map(Json)
}

/// Answers first and restarts the node afterwards.
async fn change_settings(
    State(panel): State<Arc<Panel>>,
    body: Result<Json<Form>, JsonRejection>,
) -> Result<StatusCode, Failure> {
    let Json(form) = body?;
    let change = move |config: &Config| {
        config.write(&form)?;
        config.changed.notify_one();
        Ok(StatusCode::NO_CONTENT)
    };
    panel.with_settings(change).await
}

async fn show_card(State(panel): State<Arc<Panel>>) -> Result<Json<Card>, Failure> {
    let read = |config: &Config| Ok(Card::read(config)?);
    panel.with_settings(read).await.map(Json)
}

/// Answers first and restarts the node afterwards.
async fn change_card(
    State(panel): State<Arc<Panel>>,
    body: Result<Json<Card>, JsonRejection>,
) -> Result<StatusCode, Failure> {
    let Json(card) = body?;
    let change = move |config: &Config| {
        card.write(config)?;
        config.changed.notify_one();
        Ok(StatusCode::NO_CONTENT)
    };
    panel.with_settings(change).await
}

async fn updates(State(panel): State<Arc<Panel>>) -> Result<Json<Updates>, Failure> {
    let load = |config: &Config| Ok(Updates::load(&config.home)?);
    let updates = panel.with_settings(load).await?;
    updates.map(Json).ok_or(Failure::Unknown(
        "the installer does not manage the versions of this node",
    ))
}

async fn choose_updates(
    State(panel): State<Arc<Panel>>,
    body: Result<Json<Choice>, JsonRejection>,
) -> Result<StatusCode, Failure> {
    let Json(choice) = body?;
    let save = move |config: &Config| choice.save(config);
    panel.with_settings(save).await?;
    Ok(StatusCode::NO_CONTENT)
}

fn parse_player(text: &str) -> Result<[u8; 32], Failure> {
    let mut player = [0; 32];
    hex::decode_to_slice(text, &mut player)
        .map_err(|_| Failure::Invalid("this is not the key of a player".into()))?;
    Ok(player)
}
