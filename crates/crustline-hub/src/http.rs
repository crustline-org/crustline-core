//! The HTTP interface of a Hub.
//!
//! The paths follow the architecture plan. The message formats are
//! provisional until CRUST-4 is written: all bodies are CBOR in the profile
//! of CRUST-1, with integer keys.

use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use crustline_core::Code;
use crustline_core::cbor::{self, Value};
use crustline_core::picture::{Picture, PictureHash, Size};
use crustline_core::record::{MAX_WIRE_SIZE, SubjectId};
use serde::Deserialize;

use crate::store::{CatalogPage, ListedServer, Outcome, Position, Scope, Store};
use crate::wire::{self, Info, byte_strings, map};

/// Most records in one `POST /crustline/v1/records`.
pub const MAX_BATCH: usize = 64;
/// Room for a full batch of records that are one byte too long, so that they
/// get their own result code instead of failing the whole request.
const MAX_BODY: usize = MAX_BATCH * (MAX_WIRE_SIZE + 8) + 8;

pub struct Hub {
    /// `None` after closing.
    store: Mutex<Option<Store>>,
    system_clock: Box<dyn Fn() -> u64 + Send + Sync>,
}

impl Hub {
    /// `system_clock` returns Unix milliseconds. It may go back.
    pub fn new(store: Store, system_clock: impl Fn() -> u64 + Send + Sync + 'static) -> Self {
        Self {
            store: Mutex::new(Some(store)),
            system_clock: Box::new(system_clock),
        }
    }

    /// Runs a task on the store, with the effective time, on a thread where
    /// waiting for the disk is allowed.
    pub async fn with_store<T: Send + 'static>(
        self: &Arc<Self>,
        task: impl FnOnce(&mut Store, u64) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let hub = self.clone();
        tokio::task::spawn_blocking(move || {
            // Every change is one transaction, so a panic leaves no half of it.
            let mut store = hub.store.lock().unwrap_or_else(|error| error.into_inner());
            let store = store.as_mut().context("the Hub is closing")?;
            let now = store.advance_clock((hub.system_clock)())?;
            task(store, now)
        })
        .await?
    }

    /// Saves everything. Tasks that come later fail.
    pub async fn close(self: &Arc<Self>) -> Result<()> {
        let hub = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut store = hub.store.lock().unwrap_or_else(|error| error.into_inner());
            let Some(mut store) = store.take() else {
                return Ok(());
            };
            store.advance_clock((hub.system_clock)())?;
            store.close()
        })
        .await?
    }
}

pub fn router(hub: Arc<Hub>) -> Router {
    Router::new()
        .route("/crustline/v1/info", get(info))
        .route("/crustline/v1/records", post(publish))
        .route("/crustline/v1/records/{type}/{subject}", get(records))
        .route("/crustline/v1/id/{id}", get(identity))
        .route("/crustline/v1/servers", get(servers))
        .route("/crustline/v1/projects", get(projects))
        .route("/crustline/v1/pictures", post(take_picture))
        .route("/crustline/v1/pictures/wanted", post(wanted_pictures))
        .route("/crustline/v1/pictures/{hash}", get(picture))
        .route("/crustline/v1/approved", get(approved).post(take_approved))
        .route("/crustline/v1/hubs", get(hubs))
        .route("/crustline/v1/sync/log", get(sync_log))
        .route("/crustline/v1/sync/heads", get(sync_heads))
        .route("/crustline/v1/sync/fetch", post(sync_fetch))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(hub)
}

enum Failure {
    BadRequest(&'static str),
    NotFound,
    Internal(anyhow::Error),
}

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        Self::Internal(error)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        match self {
            Self::BadRequest(reason) => (StatusCode::BAD_REQUEST, reason).into_response(),
            Self::NotFound => StatusCode::NOT_FOUND.into_response(),
            Self::Internal(error) => {
                eprintln!("request failed: {error:#}");
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        }
    }
}

struct Cbor(Value);

impl IntoResponse for Cbor {
    fn into_response(self) -> Response {
        let kind = [(header::CONTENT_TYPE, "application/cbor")];
        (kind, cbor::encode(&self.0)).into_response()
    }
}

async fn info(State(hub): State<Arc<Hub>>) -> Result<Cbor, Failure> {
    let info = hub
        .with_store(|store, now| {
            Ok(Info {
                network: store.network(),
                now,
                max_batch: MAX_BATCH as u64,
                state: store.state(now),
                scope: store.scope().clone(),
            })
        })
        .await?;
    Ok(Cbor(wire::write_info(&info)))
}

async fn publish(State(hub): State<Arc<Hub>>, body: Bytes) -> Result<Cbor, Failure> {
    let wires = read_batch(&body).ok_or(Failure::BadRequest(
        "expected a CBOR array of 1 to 64 byte strings",
    ))?;
    let results = hub
        .with_store(move |store, now| {
            let wires: Vec<_> = wires.iter().map(Vec::as_slice).collect();
            store.publish(&wires, now)
        })
        .await?;
    let results = results
        .into_iter()
        .map(|result| Value::text(result.map_or_else(Code::as_str, Outcome::as_str)));
    Ok(Cbor(Value::Array(results.collect())))
}

fn read_batch(body: &[u8]) -> Option<Vec<Vec<u8>>> {
    let wires = wire::read_byte_strings(cbor::decode(body).ok()?)?;
    (1..=MAX_BATCH).contains(&wires.len()).then_some(wires)
}

fn read_id(text: &str) -> Result<SubjectId, Failure> {
    read_32_bytes(text).map(SubjectId)
}

fn read_32_bytes(text: &str) -> Result<[u8; 32], Failure> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(text, &mut bytes)
        .map_err(|_| Failure::BadRequest("expected an identifier of 64 hexadecimal digits"))?;
    Ok(bytes)
}

async fn identity(State(hub): State<Arc<Hub>>, Path(id): Path<String>) -> Result<Cbor, Failure> {
    let id = read_id(&id)?;
    let identity = hub
        .with_store(move |store, _| store.identity(id))
        .await?
        .ok_or(Failure::NotFound)?;
    Ok(Cbor(map([
        Value::Bytes(identity.inception),
        byte_strings(identity.delegations),
        Value::Bool(identity.disputed),
    ])))
}

#[derive(Deserialize)]
struct PageQuery {
    /// Tag to continue after, in hexadecimal.
    after: Option<String>,
}

async fn records(
    State(hub): State<Arc<Hub>>,
    Path((kind, subject)): Path<(String, String)>,
    Query(query): Query<PageQuery>,
) -> Result<Cbor, Failure> {
    let subject = read_id(&subject)?;
    let after = query
        .after
        .map(hex::decode)
        .transpose()
        .map_err(|_| Failure::BadRequest("`after` is not hexadecimal"))?;
    let page = hub
        .with_store(move |store, now| store.records(&kind, subject, after.as_deref(), now))
        .await?;
    Ok(Cbor(map([
        byte_strings(page.wires),
        page.next.map_or(Value::Null, Value::Bytes),
    ])))
}

const BAD_PLACE: Failure = Failure::BadRequest("`after` is not a place in the list");

const BAD_HASHES: Failure = Failure::BadRequest("expected a CBOR array of 1 to 64 hashes");

/// The database cannot count further than this.
fn row(number: u64) -> Option<u64> {
    i64::try_from(number).is_ok().then_some(number)
}

#[derive(Deserialize)]
struct CatalogQuery {
    game: Option<String>,
    /// The value of `next` in the previous page.
    #[serde(default)]
    after: u64,
}

async fn servers(
    State(hub): State<Arc<Hub>>,
    Query(query): Query<CatalogQuery>,
) -> Result<Cbor, Failure> {
    let after = row(query.after).ok_or(BAD_PLACE)?;
    let page = hub
        .with_store(move |store, now| store.servers(query.game.as_deref(), after, now))
        .await?;
    Ok(write_page(page))
}

async fn projects(
    State(hub): State<Arc<Hub>>,
    Query(query): Query<CatalogQuery>,
) -> Result<Cbor, Failure> {
    let after = row(query.after).ok_or(BAD_PLACE)?;
    let page = hub
        .with_store(move |store, now| store.projects(query.game.as_deref(), after, now))
        .await?;
    Ok(write_page(page))
}

fn write_page(page: CatalogPage) -> Cbor {
    Cbor(map([
        write_listed(page.servers),
        page.next.map_or(Value::Null, Value::Uint),
    ]))
}

/// For each entry, what is needed to verify it.
fn write_listed(entries: Vec<ListedServer>) -> Value {
    wire::write_answers(
        entries
            .into_iter()
            .map(|entry| vec![entry.inception, entry.delegation, entry.announcement])
            .collect(),
    )
}

/// Which of these pictures the Hub does not have but would keep. Asked before
/// a picture is sent, because most of the time it is there already.
async fn wanted_pictures(State(hub): State<Arc<Hub>>, body: Bytes) -> Result<Cbor, Failure> {
    let hashes = wire::read_hashes(&body).ok_or(BAD_HASHES)?;
    let wanted = hub
        .with_store(move |store, now| {
            let mut wanted = Vec::new();
            for hash in hashes {
                if store.wants_picture(PictureHash(hash.0), now)? {
                    wanted.push(hash);
                }
            }
            Ok(wanted)
        })
        .await?;
    Ok(Cbor(wire::write_hashes(&wanted)))
}

async fn take_picture(State(hub): State<Arc<Hub>>, body: Bytes) -> Result<Cbor, Failure> {
    let Ok(Value::Bytes(bytes)) = cbor::decode(&body) else {
        return Err(Failure::BadRequest("expected a CBOR byte string"));
    };
    let Ok(picture) = Picture::new(bytes, Size::Screen) else {
        return Err(Failure::BadRequest("the file cannot be used as a picture"));
    };
    let reception = hub
        .with_store(move |store, now| store.take_picture(&picture, now))
        .await?;
    Ok(Cbor(Value::text(reception.as_str())))
}

/// The file itself, so that a web page can show it, too.
async fn picture(
    State(hub): State<Arc<Hub>>,
    Path(hash): Path<String>,
) -> Result<Response, Failure> {
    let hash = PictureHash(read_32_bytes(&hash)?);
    let bytes = hub
        .with_store(move |store, now| store.picture(hash, now))
        .await?
        .ok_or(Failure::NotFound)?;
    let picture = Picture::new(bytes, Size::Screen).map_err(anyhow::Error::from)?;
    let headers = [
        (header::CONTENT_TYPE, picture.format().media_type()),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        // It never changes, but the operator may block it.
        (header::CACHE_CONTROL, "public, max-age=86400"),
    ];
    Ok((headers, picture.into_bytes()).into_response())
}

/// The file itself, as it was signed.
async fn approved(State(hub): State<Arc<Hub>>) -> Result<Response, Failure> {
    let file = hub.with_store(|store, _| store.approved_list()).await?;
    let headers = [
        (header::CONTENT_TYPE, "application/json"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::CACHE_CONTROL, "public, max-age=60"),
    ];
    Ok((headers, file.ok_or(Failure::NotFound)?).into_response())
}

async fn take_approved(State(hub): State<Arc<Hub>>, body: Bytes) -> Result<Cbor, Failure> {
    let Ok(Value::Bytes(file)) = cbor::decode(&body) else {
        return Err(Failure::BadRequest("expected a CBOR byte string"));
    };
    let reception = hub.with_store(move |store, _| {
        let is_carried = store.carries_approved_list();
        is_carried
            .then(|| store.take_approved_list(&file))
            .transpose()
    });
    // Like a Hub that does not know the list at all.
    let reception = reception.await?.ok_or(Failure::NotFound)?;
    Ok(Cbor(Value::text(reception.as_str())))
}

async fn hubs(State(hub): State<Arc<Hub>>) -> Result<Cbor, Failure> {
    let hubs = hub.with_store(|store, now| store.hub_sample(now)).await?;
    Ok(Cbor(write_listed(hubs)))
}

#[derive(Deserialize)]
struct LogQuery {
    /// `log_id:pos`, with the first part in hexadecimal.
    since: Option<String>,
    games: Option<String>,
}

/// Reads which games are asked for: a list in hexadecimal, separated by commas.
/// Without a list, everything is.
fn read_games(games: Option<String>) -> Result<Scope, Failure> {
    games.map_or(Ok(Scope::default()), |games| {
        wire::read_games(&games).ok_or(Failure::BadRequest("`games` is not a list of games"))
    })
}

async fn sync_log(
    State(hub): State<Arc<Hub>>,
    Query(query): Query<LogQuery>,
) -> Result<Cbor, Failure> {
    let since = query
        .since
        .map(|text| read_position(&text).ok_or(Failure::BadRequest("`since` is not a position")))
        .transpose()?;
    let scope = read_games(query.games)?;
    let page = hub
        .with_store(move |store, now| store.log_page(since, &scope, now))
        .await?;
    Ok(Cbor(wire::write_log(&page)))
}

fn read_position(text: &str) -> Option<Position> {
    let (id, pos) = text.split_once(':')?;
    let mut log_id = [0; 16];
    hex::decode_to_slice(id, &mut log_id).ok()?;
    Some(Position {
        log_id,
        pos: pos.parse().ok()?,
    })
}

#[derive(Deserialize)]
struct HeadsQuery {
    /// The value of `next` in the previous page, joined by a colon.
    after: Option<String>,
    games: Option<String>,
}

async fn sync_heads(
    State(hub): State<Arc<Hub>>,
    Query(query): Query<HeadsQuery>,
) -> Result<Cbor, Failure> {
    let read = |text: &str| {
        let (section, row) = text.split_once(':')?;
        Some((section.parse().ok()?, self::row(row.parse().ok()?)?))
    };
    let after = query
        .after
        .map(|text| read(&text).ok_or(BAD_PLACE))
        .transpose()?;
    let scope = read_games(query.games)?;
    let page = hub
        .with_store(move |store, now| store.heads_page(after, &scope, now))
        .await?;
    Ok(Cbor(wire::write_heads(&page)))
}

async fn sync_fetch(State(hub): State<Arc<Hub>>, body: Bytes) -> Result<Cbor, Failure> {
    let hashes = wire::read_hashes(&body).ok_or(BAD_HASHES)?;
    let answers = hub
        .with_store(move |store, now| store.fetch(&hashes, now))
        .await?;
    Ok(Cbor(wire::write_answers(answers)))
}
