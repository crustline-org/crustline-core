//! Reading files from an update source over HTTP.

use std::error::Error as _;
use std::io;
use std::time::Duration;

use reqwest::{Client, StatusCode, redirect};
use tokio::time::{Instant, timeout, timeout_at};
use url::Url;

/// A source that keeps sending, but more slowly than this many bytes per
/// second, is given up on.
const MIN_BYTES_PER_SECOND: u64 = 1024;

const DEFAULT_STALL_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FetchError {
    #[error("{0}")]
    Http(String),

    #[error("the server answered with status {0}")]
    Status(u16),

    #[error("no data arrived in time")]
    Stalled,

    #[error("more than the expected {0} bytes were sent")]
    TooLarge(u64),

    #[error(transparent)]
    Io(#[from] io::Error),
}

impl From<reqwest::Error> for FetchError {
    fn from(error: reqwest::Error) -> Self {
        // The outer message only says that a request failed. The reason is inside.
        let mut text = error.to_string();
        let mut cause = error.source();
        while let Some(inner) = cause {
            text = inner.to_string();
            cause = inner.source();
        }
        Self::Http(text)
    }
}

/// Fails on a system that knows no certificate authorities.
fn client() -> reqwest::Result<Client> {
    Client::builder().redirect(redirect::Policy::none()).build()
}

/// A server that offers a repository directory: `metadata/` and `targets/`.
#[derive(Clone, Debug)]
pub struct Source {
    metadata: Url,
    targets: Url,
    client: Client,
    stall_timeout: Duration,
}

impl Source {
    /// A source that keeps both directories under one address.
    pub fn new(base: &Url) -> Result<Self, FetchError> {
        Self::with_client(base, client()?)
    }

    /// Uses a client that the caller has prepared, for example for a server
    /// without a certificate from an authority.
    pub fn with_client(base: &Url, client: Client) -> Result<Self, FetchError> {
        let base = as_directory(base);
        let join = |name| {
            base.join(name)
                .map_err(|error| FetchError::Http(error.to_string()))
        };
        Self::from_parts(&join("metadata/")?, &join("targets/")?, client)
    }

    pub fn with_urls(metadata: &Url, targets: &Url) -> Result<Self, FetchError> {
        Self::from_parts(metadata, targets, client()?)
    }

    fn from_parts(metadata: &Url, targets: &Url, client: Client) -> Result<Self, FetchError> {
        for url in [metadata, targets] {
            if url.cannot_be_a_base() || !matches!(url.scheme(), "http" | "https") {
                return Err(FetchError::Http(format!("unsupported address {url}")));
            }
        }
        Ok(Self {
            metadata: as_directory(metadata),
            targets: as_directory(targets),
            client,
            stall_timeout: DEFAULT_STALL_TIMEOUT,
        })
    }

    /// Gives up when the source sends nothing for this long.
    #[must_use]
    pub fn stall_timeout(mut self, limit: Duration) -> Self {
        self.stall_timeout = limit;
        self
    }

    /// Reads a metadata file into memory. `name` is already percent-encoded.
    pub(crate) async fn metadata(
        &self,
        name: &str,
        limit: u64,
    ) -> Result<Option<Vec<u8>>, FetchError> {
        let url = self
            .metadata
            .join(name)
            .map_err(|error| FetchError::Http(error.to_string()))?;
        let mut content = Vec::new();
        let found = self
            .read(url, limit, |chunk| {
                content.extend_from_slice(chunk);
                Ok(())
            })
            .await?;
        Ok(found.then_some(content))
    }

    /// Streams a release file into `sink`. Returns `false` if it does not exist.
    pub(crate) async fn target(
        &self,
        path: &str,
        limit: u64,
        sink: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<bool, FetchError> {
        let mut url = self.targets.clone();
        url.path_segments_mut()
            .expect("checked when the source was created")
            .pop_if_empty()
            .extend(path.split('/'));
        self.read(url, limit, sink).await
    }

    async fn read(
        &self,
        url: Url,
        limit: u64,
        mut sink: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<bool, FetchError> {
        let stalled = |_| FetchError::Stalled;
        let deadline = Instant::now()
            + self.stall_timeout * 2
            + Duration::from_secs(limit / MIN_BYTES_PER_SECOND);

        let request = self.client.get(url).send();
        let mut response = timeout(self.stall_timeout, request)
            .await
            .map_err(stalled)??;
        match response.status() {
            // Object stores answer 403 for a missing file.
            StatusCode::NOT_FOUND | StatusCode::FORBIDDEN => return Ok(false),
            StatusCode::OK => {}
            other => return Err(FetchError::Status(other.as_u16())),
        }

        let mut received = 0;
        loop {
            let next = timeout(self.stall_timeout, response.chunk());
            let chunk = timeout_at(deadline, next)
                .await
                .map_err(stalled)?
                .map_err(stalled)??;
            let Some(chunk) = chunk else {
                return Ok(true);
            };
            received += chunk.len() as u64;
            if received > limit {
                return Err(FetchError::TooLarge(limit));
            }
            sink(&chunk)?;
        }
    }
}

/// `Url::join` replaces the last segment unless the path ends with a slash.
fn as_directory(url: &Url) -> Url {
    let mut url = url.clone();
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    url
}
