//! The page, which is served only within this machine. It opens with a link that
//! works once, like the panel of a node.

use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::Result;
use axum::body::Bytes;
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use crustline_core::announcement::About;
use crustline_core::picture::{Picture, PictureHash, Size};
use crustline_net::loopback::{bearer, local_host};
use crustline_net::system_clock;
use crustline_node::panel::access::{Access, Code};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::book::{Action, Book, Decision, List, Note, Status};
use crate::content::{Content, Edit, Key};
use crate::daily;
use crate::look::{Look, Seen};
use crate::publish::{PlaceState, Published, Publisher};
use crate::release::{self, Releases};

/// Two pictures in Base64.
const MAX_BODY: usize = 512 * 1024;
const NOTES: usize = 100;

pub struct Desk {
    access: Access,
    look: Look,
    book: Mutex<Book>,
    /// What the Hubs said last. Decisions are about this.
    seen: Mutex<View>,
    /// `None` if the desk only collects decisions.
    publisher: Option<Publisher>,
    /// `None` if the desk does not release anything.
    releases: Option<Releases>,
    /// Only one at a time.
    publishing: Mutex<()>,
}

#[derive(Default)]
struct View {
    servers: Vec<Seen>,
    /// Unix milliseconds, or 0 before the first answer.
    at: u64,
    /// Why the last attempt failed.
    problem: Option<String>,
}

impl Desk {
    pub fn new(
        look: Look,
        book: Book,
        publisher: Option<Publisher>,
        releases: Option<Releases>,
    ) -> Result<Self> {
        Ok(Self {
            access: Access::new()?,
            look,
            book: Mutex::new(book),
            seen: Mutex::default(),
            publisher,
            releases,
            publishing: Mutex::default(),
        })
    }

    /// Lets one browser in.
    pub fn new_code(&self) -> Result<String> {
        self.access.new_code(system_clock())
    }

    pub async fn refresh(&self) {
        let update = async {
            if let Some(publisher) = &self.publisher
                && let Err(error) = publisher.update().await
            {
                eprintln!("{error:#}");
            }
        };
        let (result, ()) = tokio::join!(self.look.servers(), update);
        let mut seen = self.seen.lock().await;
        match result {
            Ok(servers) => {
                *seen = View {
                    servers,
                    at: system_clock(),
                    problem: None,
                }
            }
            // What was seen before stays, with its time.
            Err(error) => seen.problem = Some(format!("{error:#}")),
        }
    }

    /// Keeps the releases from expiring while the desk is open.
    pub async fn renew_releases(&self) -> Result<()> {
        let Some(releases) = &self.releases else {
            return Ok(());
        };
        releases.look().await?;
        // Before the first release there is nothing that could expire.
        if releases.is_on_a_hub().await {
            let _one = self.publishing.lock().await;
            if releases.renew(false).await? {
                releases.send().await?;
            }
        }
        Ok(())
    }

    pub fn router(self: Arc<Self>) -> Router {
        let owner_only = Router::new()
            .route("/api/overview", get(overview))
            .route("/api/refresh", post(refresh))
            .route("/api/decisions", post(decide))
            .route("/api/edits", post(edit))
            .route("/api/pictures/{hash}", get(picture))
            .route("/api/publish", post(publish))
            .route("/api/releases", get(releases))
            .route("/api/releases/{step}", post(release))
            .route_layer(from_fn_with_state(self.clone(), require_session));
        Router::new()
            .route("/api/session", post(sign_in))
            .merge(owner_only)
            .merge(assets())
            .layer(DefaultBodyLimit::max(MAX_BODY))
            .layer(from_fn(only_this_page))
            .with_state(self)
    }
}

macro_rules! assets {
    ($($path:literal => $file:literal, $kind:literal;)*) => {
        fn assets() -> Router<Arc<Desk>> {
            Router::new()$(.route($path, get(|| async {
                let bytes: &'static [u8] = include_bytes!($file);
                ([(header::CONTENT_TYPE, $kind)], bytes)
            })))*
        }
    };
}

// The look is that of the panel of a node.
assets! {
    "/" => "assets/index.html", "text/html; charset=utf-8";
    "/desk.css" => "assets/desk.css", "text/css; charset=utf-8";
    "/desk.js" => "assets/desk.js", "text/javascript; charset=utf-8";
    "/russian.js" => "assets/russian.js", "text/javascript; charset=utf-8";
    "/panel.css" => "../../crustline-node/src/panel/assets/panel.css", "text/css; charset=utf-8";
    "/logo.png" => "../../crustline-node/src/panel/assets/logo.png", "image/png";
    "/fonts/manrope.ttf" => "../../crustline-node/src/panel/assets/fonts/manrope.ttf", "font/ttf";
}

enum Failure {
    SignedOut,
    /// The page explains these by their code.
    Refused(&'static str),
    Failed(anyhow::Error),
}

#[derive(Serialize)]
struct Explanation {
    code: &'static str,
    detail: Option<String>,
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let (status, code, detail) = match self {
            Self::SignedOut => (StatusCode::UNAUTHORIZED, "signed-out", None),
            Self::Refused(code) => (StatusCode::CONFLICT, code, None),
            Self::Failed(error) => {
                let detail = Some(format!("{error:#}"));
                (StatusCode::INTERNAL_SERVER_ERROR, "failed", detail)
            }
        };
        (status, Json(Explanation { code, detail })).into_response()
    }
}

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

impl From<JsonRejection> for Failure {
    fn from(_: JsonRejection) -> Self {
        Self::Refused("malformed")
    }
}

/// Refuses requests that a website in the same browser could cause.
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
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; \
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
    State(desk): State<Arc<Desk>>,
    request: Request,
    next: Next,
) -> Result<Response, Failure> {
    let session = bearer(request.headers()).ok_or(Failure::SignedOut)?;
    if !desk.access.is_session(session, system_clock()) {
        return Err(Failure::SignedOut);
    }
    Ok(next.run(request).await)
}

#[derive(Serialize)]
struct Session {
    session: String,
}

async fn sign_in(
    State(desk): State<Arc<Desk>>,
    body: Result<Json<Code>, JsonRejection>,
) -> Result<Json<Session>, Failure> {
    let Json(Code { code }) = body?;
    let session = desk.access.redeem(&code, system_clock())?;
    let session = session.ok_or(Failure::SignedOut)?;
    Ok(Json(Session { session }))
}

/// One server as the page shows it.
#[derive(Serialize)]
struct Row {
    key: Key,
    status: Status,
    /// `None` if no Hub lists it.
    now: Option<Content>,
    /// Names `now` in a decision.
    fingerprint: Option<String>,
    approved: Option<Content>,
    edit: Edit,
    /// What players see, or `None` if they do not see it.
    shown: Option<Content>,
    /// It is above those that nobody has looked at.
    is_listed: bool,
    /// It waits for a decision, because its name is that of a server in the list.
    is_held: bool,
    players: u64,
    max_players: u64,
    hubs: usize,
    at: Option<u64>,
    is_complete: bool,
    /// It runs no node, so there is nothing to decide but whether players see it.
    is_outside: bool,
    has_hidden_characters: bool,
}

#[derive(Serialize)]
struct Overview {
    rows: Vec<Row>,
    hubs: usize,
    seen_at: u64,
    problem: Option<String>,
    /// What the decisions amount to.
    list: List,
    published: Option<Published>,
    /// Where players look for it.
    places: Vec<PlaceState>,
    can_publish: bool,
    can_release: bool,
    journal: Vec<Note>,
}

impl Row {
    fn new(key: Key, decision: Option<&Decision>, seen: Option<&Seen>, list: &List) -> Self {
        let now = seen.map(|seen| seen.content.clone());
        let nobody = Decision::new(key.clone());
        let decision = decision.unwrap_or(&nobody);
        let shown = decision.shown(now.as_ref());
        let is_refused = list.refused.contains(&key.id);
        let name = shown.as_ref().map_or("", |shown| &shown.name);
        let is_held = !is_refused && list.is_held(&key.id, name);
        let is_outside = seen.is_some_and(|seen| seen.is_outside);
        let status = match decision.status(now.as_ref()) {
            _ if is_refused => Status::Blocked,
            // No picture is needed for that decision.
            Status::Plain | Status::Rejected if is_held && !is_outside => Status::New,
            status => status,
        };
        Self {
            status,
            fingerprint: now.as_ref().map(Content::fingerprint),
            approved: decision.approved.clone(),
            edit: decision.edit.clone(),
            shown: shown.filter(|_| !is_refused && !is_held),
            is_listed: list.servers.iter().any(|server| server.id == key.id),
            is_held,
            key,
            players: seen.map_or(0, |seen| seen.players),
            max_players: seen.map_or(0, |seen| seen.max_players),
            hubs: seen.map_or(0, |seen| seen.hubs),
            at: seen.filter(|_| !is_outside).map(|seen| seen.at),
            is_complete: seen.is_none_or(|seen| seen.is_complete),
            is_outside,
            has_hidden_characters: now.as_ref().is_some_and(Content::has_hidden_characters),
            now,
        }
    }
}

async fn overview(State(desk): State<Arc<Desk>>) -> Result<Json<Overview>, Failure> {
    let seen = desk.seen.lock().await;
    let book = desk.book.lock().await;
    let publisher = desk.publisher.as_ref();
    let (published, places) = match publisher {
        Some(publisher) => (publisher.published().await?, publisher.places().await),
        None => (None, Vec::new()),
    };
    let list = book.list(published.as_ref().map(|published| &published.list));
    let find = |key: &Key| seen.servers.iter().find(|seen| seen.key == *key);
    // Those with a decision first, in the order of the launcher.
    let decided = book.decisions().iter();
    let decided = decided.map(|decision| {
        let key = &decision.key;
        Row::new(key.clone(), Some(decision), find(key), &list)
    });
    let others = seen.servers.iter();
    let others = others.filter(|seen| book.decision(&seen.key).is_none());
    let others = others.map(|seen| Row::new(seen.key.clone(), None, Some(seen), &list));
    Ok(Json(Overview {
        rows: decided.chain(others).collect(),
        hubs: desk.look.hub_count(),
        seen_at: seen.at,
        problem: seen.problem.clone(),
        list,
        published,
        places,
        can_publish: publisher.is_some(),
        can_release: desk.releases.is_some(),
        journal: book.journal(NOTES)?,
    }))
}

async fn refresh(state: State<Arc<Desk>>) -> Result<Json<Overview>, Failure> {
    state.refresh().await;
    overview(state).await
}

#[derive(Deserialize)]
struct Choice {
    key: Key,
    action: Action,
    /// The content that the owner looked at.
    fingerprint: Option<String>,
}

async fn decide(
    state: State<Arc<Desk>>,
    body: Result<Json<Choice>, JsonRejection>,
) -> Result<Json<Overview>, Failure> {
    let Json(choice) = body?;
    let desk = &state.0;
    let seen = {
        let view = desk.seen.lock().await;
        let mut servers = view.servers.iter();
        servers.find(|seen| seen.key == choice.key).cloned()
    };
    let is_outside = seen.as_ref().is_some_and(|seen| seen.is_outside);
    if is_outside && !matches!(choice.action, Action::Block | Action::Unblock) {
        return Err(Failure::Refused("malformed"));
    }
    let content = seen.as_ref().map(|seen| &seen.content);
    let mut pictures = Vec::new();
    if matches!(
        choice.action,
        Action::Approve | Action::Reject | Action::Keep
    ) {
        let content = content.ok_or(Failure::Refused("gone"))?;
        if choice.fingerprint != Some(content.fingerprint()) {
            return Err(Failure::Refused("outdated"));
        }
        if choice.action == Action::Approve {
            if !seen.as_ref().is_some_and(|seen| seen.is_complete) {
                return Err(Failure::Refused("incomplete"));
            }
            for hash in content.pictures() {
                let picture = find_picture(desk, hash).await?;
                // Nobody can approve what they have not seen.
                pictures.push((hash, picture.ok_or(Failure::Refused("no-picture"))?));
            }
        }
    } else if content.is_none() && desk.book.lock().await.decision(&choice.key).is_none() {
        return Err(Failure::Refused("gone"));
    }
    {
        let mut book = desk.book.lock().await;
        for (hash, picture) in &pictures {
            book.keep_picture(hash, picture.bytes())?;
        }
        book.decide(&choice.key, choice.action, content, system_clock())?;
    }
    overview(state).await
}

#[derive(Deserialize)]
struct Change {
    key: Key,
    edit: Edit,
    /// New pictures in Base64. They count instead of those in `edit`.
    file: Option<String>,
    project_file: Option<String>,
}

async fn edit(
    state: State<Arc<Desk>>,
    body: Result<Json<Change>, JsonRejection>,
) -> Result<Json<Overview>, Failure> {
    let Json(Change {
        key,
        mut edit,
        file,
        project_file,
    }) = body?;
    let is_line = |text: &Option<String>| {
        let mut text = text.iter().filter(|text| !text.is_empty());
        text.all(|text| About::is_summary(text))
    };
    let texts = [
        &edit.name,
        &edit.mode,
        &edit.summary,
        &edit.project_name,
        &edit.project_summary,
    ];
    let is_mode = |mode: &String| mode.chars().count() <= About::MAX_MODE;
    if !texts.into_iter().all(is_line) || !edit.mode.as_ref().is_none_or(is_mode) {
        return Err(Failure::Refused("bad-text"));
    }
    let content = {
        let view = state.seen.lock().await;
        let mut servers = view.servers.iter();
        servers
            .find(|seen| seen.key == key && !seen.is_outside)
            .map(|seen| seen.content.clone())
    };
    let mut book = state.book.lock().await;
    let known = book.decision(&key).map(|decision| decision.edit.clone());
    if content.is_none() && known.is_none() {
        return Err(Failure::Refused("gone"));
    }
    let known = known.unwrap_or_default();
    let mut files = Vec::new();
    for (file, place, known) in [
        (file, &mut edit.picture, known.picture),
        (
            project_file,
            &mut edit.project_picture,
            known.project_picture,
        ),
    ] {
        if let Some(file) = file {
            let bytes = BASE64_STANDARD.decode(file);
            let bytes = bytes.map_err(|_| Failure::Refused("malformed"))?;
            let picture = Picture::new(bytes, Size::List);
            let picture = picture.map_err(|_| Failure::Refused("bad-picture"))?;
            *place = Some(hex::encode(picture.hash().0));
            files.push(picture);
        } else if place.as_ref().is_some_and(|hash| !hash.is_empty()) && *place != known {
            // Only pictures that came through here are kept.
            return Err(Failure::Refused("no-picture"));
        }
    }
    for picture in files {
        book.keep_picture(&hex::encode(picture.hash().0), picture.bytes())?;
    }
    book.edit(&key, edit, content.as_ref(), system_clock())?;
    drop(book);
    overview(state).await
}

async fn find_picture(desk: &Desk, hash: &str) -> Result<Option<Picture>, Failure> {
    let mut bytes = [0; 32];
    // The text also names a file, so nothing but digits may pass.
    if hex::decode_to_slice(hash, &mut bytes).is_err() || hash != hex::encode(bytes) {
        return Err(Failure::Refused("malformed"));
    }
    let hash = PictureHash(bytes);
    let kept = desk.book.lock().await.picture(&hex::encode(bytes));
    let kept = kept.and_then(|bytes| Picture::new(bytes, Size::Screen).ok());
    if let Some(picture) = kept.filter(|picture| picture.hash() == hash) {
        return Ok(Some(picture));
    }
    Ok(desk.look.picture(hash).await)
}

async fn picture(
    State(desk): State<Arc<Desk>>,
    Path(hash): Path<String>,
) -> Result<Response, Failure> {
    let picture = find_picture(&desk, &hash).await?;
    let picture = picture.ok_or(Failure::Refused("no-picture"))?;
    let kind = [(header::CONTENT_TYPE, picture.format().media_type())];
    Ok((kind, Bytes::from(picture.into_bytes())).into_response())
}

/// Both lists as the page showed them.
#[derive(Deserialize)]
struct Publication {
    list: List,
    published: Option<Published>,
}

async fn publish(
    state: State<Arc<Desk>>,
    body: Result<Json<Publication>, JsonRejection>,
) -> Result<Json<Overview>, Failure> {
    let Json(wanted) = body?;
    let desk = state.0.clone();
    // Goes on if the page is closed, so that nothing is left half done.
    let task = tokio::spawn(async move {
        let publisher = desk.publisher.as_ref();
        let publisher = publisher.ok_or(Failure::Refused("no-publisher"))?;
        let Ok(_one) = desk.publishing.try_lock() else {
            return Err(Failure::Refused("busy"));
        };
        let mut pictures = BTreeMap::new();
        {
            let book = desk.book.lock().await;
            // The publisher makes sure that `published` is what players have.
            let published = wanted.published.as_ref().map(|published| &published.list);
            if book.list(published) != wanted.list {
                return Err(Failure::Refused("outdated"));
            }
            for hash in wanted.list.pictures() {
                // Those of a server without a decision here are with the published list.
                let picture = book.picture(hash).or_else(|| publisher.picture(hash));
                let picture = picture.ok_or(Failure::Refused("lost-picture"))?;
                pictures.insert(hash.clone(), picture);
            }
        }
        let (list, seen) = (&wanted.list, &wanted.published);
        publisher.publish(list, &pictures, seen).await?;
        desk.book.lock().await.note_publication(system_clock())?;
        Ok(())
    });
    task.await
        .map_err(|error| Failure::Failed(error.into()))??;
    overview(state).await
}

#[derive(Serialize)]
struct ReleaseView {
    #[serde(flatten)]
    view: release::View,
    can_be_daily: bool,
    is_daily: bool,
}

async fn releases(State(desk): State<Arc<Desk>>) -> Result<Json<ReleaseView>, Failure> {
    let releases = desk.releases.as_ref();
    let releases = releases.ok_or(Failure::Refused("no-releases"))?;
    Ok(Json(ReleaseView {
        view: releases.view().await?,
        can_be_daily: daily::is_possible(),
        is_daily: daily::is_arranged().await,
    }))
}

#[derive(Deserialize)]
struct Step {
    version: Option<String>,
    /// The staged release that the owner looked at.
    fingerprint: Option<String>,
    /// The name of a key on a drive. Without it, the key of this computer signs.
    drive: Option<String>,
}

async fn release(
    state: State<Arc<Desk>>,
    Path(name): Path<String>,
    body: Result<Json<Step>, JsonRejection>,
) -> Result<Json<ReleaseView>, Failure> {
    let Json(step) = body?;
    let desk = state.0.clone();
    // Goes on if the page is closed, so that nothing is left half done.
    let task = tokio::spawn(async move {
        let Ok(_one) = desk.publishing.try_lock() else {
            return Err(Failure::Refused("busy"));
        };
        desk.take_step(&name, step).await
    });
    task.await
        .map_err(|error| Failure::Failed(error.into()))??;
    releases(state).await
}

impl Desk {
    async fn take_step(&self, name: &str, step: Step) -> Result<(), Failure> {
        let malformed = || Failure::Refused("malformed");
        let releases = self.releases.as_ref();
        let releases = releases.ok_or(Failure::Refused("no-releases"))?;
        let fingerprint = step.fingerprint.as_deref().ok_or_else(malformed);
        match name {
            "look" => releases.look().await?,
            "prepare" => {
                let version = step.version.as_deref().ok_or_else(malformed)?;
                releases.prepare(version).await?;
            }
            "sign" => {
                let version = match &step.drive {
                    Some(drive) => releases.sign_with_drive(fingerprint?, drive).await?,
                    None => releases.sign_here(fingerprint?).await?,
                };
                self.note_release("sign", &version).await?;
            }
            "publish" => {
                let version = releases.publish(fingerprint?).await?;
                self.note_release("release", &version).await?;
                releases.send().await?;
            }
            "send" => releases.send().await?,
            "renew" => {
                releases.renew(true).await?;
                releases.send().await?;
            }
            "discard" => releases.discard()?,
            "daily" => daily::arrange(&releases.signer).await?,
            "not-daily" => daily::stop().await?,
            _ => return Err(malformed()),
        }
        Ok(())
    }

    async fn note_release(&self, action: &str, version: &str) -> Result<()> {
        let book = self.book.lock().await;
        book.note_release(action, version, system_clock())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_text_has_a_translation() {
        let (script, russian) = (
            include_str!("assets/desk.js"),
            include_str!("assets/russian.js"),
        );
        let page = include_str!("assets/index.html");
        let marked = page
            .split("data-t>")
            .skip(1)
            .map(|rest| &rest[..rest.find('<').unwrap()]);
        // Not the end of a longer name, such as `get`.
        let is_call = |at: &usize| !script[..*at].ends_with(|c: char| c.is_alphanumeric());
        let called = script
            .match_indices("t('")
            .map(|(at, _)| at)
            .filter(is_call);
        let called = called.map(|at| script[at + 3..].split('\'').next().unwrap());
        let texts: Vec<_> = marked
            .chain(called)
            .filter(|text| !text.is_empty())
            .collect();
        assert!(texts.len() > 50);
        for text in texts {
            // Single words stand without quotes.
            let is_known = [format!("'{text}':"), format!("  {text}:")];
            assert!(
                is_known.iter().any(|entry| russian.contains(entry)),
                "russian.js has no entry for: {text}"
            );
        }
    }
}
