//! The HTTP interface of a Hub.
//!
//! The paths follow the architecture plan. The message formats are
//! provisional until CRUST-4 is written: all bodies are CBOR in the profile
//! of CRUST-1, with integer keys.

use std::sync::{Arc, Mutex};

use anyhow::Result;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use crustline_core::Code;
use crustline_core::cbor::{self, Value};
use crustline_core::record::{MAX_WIRE_SIZE, SubjectId};
use serde::Deserialize;

use crate::store::{Outcome, Store};

/// Most records in one `POST /crustline/v1/records`.
pub const MAX_BATCH: usize = 64;
/// Room for a full batch of records that are one byte too long, so that they
/// get their own result code instead of failing the whole request.
const MAX_BODY: usize = MAX_BATCH * (MAX_WIRE_SIZE + 8) + 8;

pub struct Hub {
    store: Mutex<Store>,
    system_clock: Box<dyn Fn() -> u64 + Send + Sync>,
}

impl Hub {
    /// `system_clock` returns Unix milliseconds. It may go back.
    pub fn new(store: Store, system_clock: impl Fn() -> u64 + Send + Sync + 'static) -> Self {
        Self {
            store: Mutex::new(store),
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
            let now = store.advance_clock((hub.system_clock)())?;
            task(&mut store, now)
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

impl Cbor {
    fn map<const N: usize>(values: [Value; N]) -> Self {
        let keys = (0..).map(Value::Uint);
        Self(Value::Map(keys.zip(values).collect()))
    }
}

impl IntoResponse for Cbor {
    fn into_response(self) -> Response {
        let kind = [(header::CONTENT_TYPE, "application/cbor")];
        (kind, cbor::encode(&self.0)).into_response()
    }
}

fn byte_strings(items: Vec<Vec<u8>>) -> Value {
    Value::Array(items.into_iter().map(Value::Bytes).collect())
}

async fn info(State(hub): State<Arc<Hub>>) -> Result<Cbor, Failure> {
    let (network, now) = hub
        .with_store(|store, now| Ok((store.network(), now)))
        .await?;
    Ok(Cbor::map([
        Value::Bytes(network.0.into()),
        Value::Uint(now),
        Value::Uint(MAX_BATCH as u64),
    ]))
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
    let Value::Array(items) = cbor::decode(body).ok()? else {
        return None;
    };
    if !(1..=MAX_BATCH).contains(&items.len()) {
        return None;
    }
    let wires = items.into_iter().map(|item| match item {
        Value::Bytes(wire) => Some(wire),
        _ => None,
    });
    wires.collect()
}

fn read_id(text: &str) -> Result<SubjectId, Failure> {
    let mut id = [0; 32];
    hex::decode_to_slice(text, &mut id)
        .map_err(|_| Failure::BadRequest("expected an identifier of 64 hexadecimal digits"))?;
    Ok(SubjectId(id))
}

async fn identity(State(hub): State<Arc<Hub>>, Path(id): Path<String>) -> Result<Cbor, Failure> {
    let id = read_id(&id)?;
    let identity = hub
        .with_store(move |store, _| store.identity(id))
        .await?
        .ok_or(Failure::NotFound)?;
    Ok(Cbor::map([
        Value::Bytes(identity.inception),
        byte_strings(identity.delegations),
        Value::Bool(identity.disputed),
    ]))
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
    Ok(Cbor::map([
        byte_strings(page.wires),
        page.next.map_or(Value::Null, Value::Bytes),
    ]))
}
