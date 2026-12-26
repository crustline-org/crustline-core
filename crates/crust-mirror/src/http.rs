//! The part of a Hub's HTTP interface that carries updates.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path as UrlPath, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get_service, post, put};
use crust_updater::{RepoId, Source, fetch_verified};
use crustline_core::cbor::{self, Value};
use crustline_net::failure::LastFailure;
use crustline_net::hub::HubConnector;
use http_body_util::BodyExt;
use jiff::Timestamp;
use tokio::sync::{Semaphore, SemaphorePermit};
use tokio::time::{Instant, MissedTickBehavior, timeout, timeout_at};
use tower_http::services::ServeDir;
use url::Url;

use crate::repository::{Incoming, Offer, Refusal, Repository};

/// Room for a long chain of roots and all other metadata.
const MAX_OFFER: usize = 1024 * 1024;
/// Offers and uploads that are handled at one time, from all senders together.
const MAX_REQUESTS: usize = 8;
const STALL_TIMEOUT: Duration = Duration::from_secs(20);
/// A slower sender is given up on, so that it cannot hold a place for long.
const MIN_BYTES_PER_SECOND: u64 = 16 * 1024;

/// Carries the repositories that the operator has declared.
pub struct Mirror {
    data: PathBuf,
    clock: Box<dyn Fn() -> Timestamp + Send + Sync>,
    repositories: BTreeMap<String, Arc<Repository>>,
    requests: Semaphore,
    stall_timeout: Duration,
}

impl Mirror {
    /// Keeps everything in the directory `data`.
    pub fn new(data: &Path) -> Self {
        Self {
            data: data.to_owned(),
            clock: Box::new(Timestamp::now),
            repositories: BTreeMap::new(),
            requests: Semaphore::new(MAX_REQUESTS),
            stall_timeout: STALL_TIMEOUT,
        }
    }

    /// Uses another clock than that of the system.
    #[must_use]
    pub fn clock(mut self, clock: impl Fn() -> Timestamp + Send + Sync + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    /// Gives up on an upload or a source that sends nothing for this long.
    #[must_use]
    pub fn stall_timeout(mut self, limit: Duration) -> Self {
        self.stall_timeout = limit;
        self
    }

    /// Starts to carry a repository. The operator vouches for its first root by
    /// naming the RepoID, as for an updater.
    pub async fn declare(&mut self, first_root: &[u8], id: &RepoId) -> Result<()> {
        let actual = RepoId::of(first_root);
        ensure!(actual == *id, "the root has RepoID {actual}, expected {id}");
        let id = id.to_string();
        let repository = Repository::open(&self.data.join(&id), first_root, (self.clock)())
            .await
            .with_context(|| format!("cannot open the mirror of {id}"))?;
        self.repositories.insert(id, Arc::new(repository));
        Ok(())
    }

    /// Brings a repository up to date from another mirror or file server.
    ///
    /// The address must come from the operator. This does not check where it leads.
    pub async fn pull(&self, id: &RepoId, address: &Url) -> Result<()> {
        self.pull_from(id, Source::new(address)?).await
    }

    async fn pull_from(&self, id: &RepoId, source: Source) -> Result<()> {
        let repository = self
            .repositories
            .get(&id.to_string())
            .context("this repository is not declared")?;
        let source = source.stall_timeout(self.stall_timeout);
        let missing = match repository.adopt(source.clone(), (self.clock)()).await {
            Err(Refusal::Behind) => return Ok(()),
            result => result?,
        };
        // One bad file does not keep the others from arriving.
        let mut failures = Vec::new();
        for target in missing {
            let path = target.path.clone();
            let mut incoming = repository.receive(target.clone())?;
            match fetch_verified(&source, &target, &mut incoming).await {
                Ok(()) => finish(incoming).await?,
                Err(reason) => failures.push(format!("{path}: {reason}")),
            }
        }
        if !failures.is_empty() {
            bail!("{}", failures.join("; "));
        }
        Ok(())
    }

    /// Reads the declared repositories from another Hub, again and again.
    pub async fn follow(&self, hub: &HubConnector, interval: Duration) {
        let mut interval = tokio::time::interval(interval);
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut last_failures = BTreeMap::new();
        loop {
            interval.tick().await;
            for id in self.repositories.keys() {
                let result = async {
                    let client = hub.connect().await?;
                    let base = hub.url(&format!("mirror/{id}/"))?;
                    let source = Source::with_client(&base, client)?;
                    self.pull_from(&id.parse()?, source).await
                };
                // A Hub need not carry the same repositories, so a failure that
                // repeats is reported once.
                let last_failure: &mut LastFailure = last_failures.entry(id).or_default();
                match result.await {
                    Ok(()) => {
                        last_failure.end();
                    }
                    Err(error) => {
                        let failure = format!("{error:#}");
                        if last_failure.is_news(&failure) {
                            eprintln!("cannot read updates {id} from {}: {failure}", hub.address());
                        }
                    }
                }
            }
        }
    }

    fn start_request(&self) -> Result<SemaphorePermit<'_>, Failure> {
        self.requests.try_acquire().map_err(|_| Failure::Busy)
    }
}

/// The routes of all declared repositories.
///
/// Everything under `/crustline/v1/mirror/{RepoID}/` can be given to an updater
/// as a source.
pub fn router(mirror: Arc<Mirror>) -> Router {
    let mut router = Router::new();
    for (id, repository) in &mirror.repositories {
        // The routes below are also the paths inside this directory.
        let files = ServeDir::new(repository.public()).append_index_html_on_directories(false);
        let state = (mirror.clone(), repository.clone());
        let repository = Router::new()
            .route("/offer", post(receive_offer))
            .route("/metadata/{name}", get_service(files.clone()))
            .route("/targets/{role}/{name}", put(upload).get_service(files))
            .layer(DefaultBodyLimit::max(MAX_OFFER))
            .with_state(state);
        router = router.nest(&format!("/crustline/v1/mirror/{id}"), repository);
    }
    router
}

type Shared = State<(Arc<Mirror>, Arc<Repository>)>;

enum Failure {
    BadRequest(&'static str),
    NotListed,
    Stalled,
    Busy,
    Refused(Refusal),
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::Refused(error.into())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let (status, text) = match self {
            Self::BadRequest(reason) => (StatusCode::BAD_REQUEST, reason.to_owned()),
            Self::NotListed => (
                StatusCode::NOT_FOUND,
                "the current metadata does not list this file".to_owned(),
            ),
            Self::Stalled => (
                StatusCode::REQUEST_TIMEOUT,
                "the file arrives too slowly".to_owned(),
            ),
            Self::Busy => (
                StatusCode::SERVICE_UNAVAILABLE,
                "too many offers at once, try again later".to_owned(),
            ),
            Self::Refused(refusal) => {
                let status = match &refusal {
                    Refusal::Behind => StatusCode::CONFLICT,
                    Refusal::Invalid(_) => StatusCode::UNPROCESSABLE_ENTITY,
                    Refusal::Internal(error) => {
                        eprintln!("cannot mirror an update: {error}");
                        StatusCode::INTERNAL_SERVER_ERROR
                    }
                };
                (status, refusal.to_string())
            }
        };
        (status, text).into_response()
    }
}

/// Takes a set of metadata and answers with the files it lists that are missing.
async fn receive_offer(
    State((mirror, repository)): Shared,
    body: Bytes,
) -> Result<Response, Failure> {
    let _place = mirror.start_request()?;
    let offer = read_offer(&body).ok_or(Failure::BadRequest(
        "expected a CBOR array of pairs, each a file name and its content",
    ))?;
    let missing = repository.adopt(offer, (mirror.clock)()).await?;
    let missing = missing
        .into_iter()
        .map(|target| Value::Text(target.stored_path));
    let kind = [(header::CONTENT_TYPE, "application/cbor")];
    Ok((kind, cbor::encode(&Value::Array(missing.collect()))).into_response())
}

fn read_offer(body: &[u8]) -> Option<Offer> {
    let Value::Array(files) = cbor::decode(body).ok()? else {
        return None;
    };
    let files = files.into_iter().map(|file| {
        let Value::Array(pair) = file else {
            return None;
        };
        match <[Value; 2]>::try_from(pair).ok()? {
            [Value::Text(name), Value::Bytes(content)] => Some((name, content)),
            _ => None,
        }
    });
    files.collect::<Option<_>>().map(Offer)
}

/// Takes one file that the current metadata lists.
async fn upload(
    State((mirror, repository)): Shared,
    UrlPath((role, name)): UrlPath<(String, String)>,
    body: Body,
) -> Result<(), Failure> {
    let _place = mirror.start_request()?;
    let target = repository
        .listed(&format!("{role}/{name}"))
        .ok_or(Failure::NotListed)?;
    if repository.has(&target) {
        return Ok(());
    }
    let transfer = Duration::from_secs(target.length / MIN_BYTES_PER_SECOND);
    let deadline = Instant::now() + mirror.stall_timeout + transfer;
    let mut incoming = repository.receive(target)?;
    let mut body = body;
    loop {
        let next = timeout(mirror.stall_timeout, body.frame());
        let next = timeout_at(deadline, next).await;
        let Ok(Ok(next)) = next else {
            return Err(Failure::Stalled);
        };
        let Some(frame) = next else {
            break;
        };
        let frame = frame.map_err(|_| Failure::BadRequest("the file was cut off"))?;
        if let Some(chunk) = frame.data_ref()
            && let Err(error) = incoming.write_all(chunk)
        {
            return Err(match error.kind() {
                std::io::ErrorKind::InvalidData => Refusal::Invalid(error.to_string()).into(),
                _ => error.into(),
            });
        }
    }
    Ok(finish(incoming).await?)
}

/// Waiting for a large file to reach the disk must not hold up other requests.
async fn finish(incoming: Incoming) -> Result<(), Refusal> {
    tokio::task::spawn_blocking(|| incoming.finish())
        .await
        .map_err(std::io::Error::other)?
}
