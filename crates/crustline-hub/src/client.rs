//! Reads another Hub over HTTP.

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use crustline_core::cbor;
use crustline_core::record::{Network, RecordHash};
use reqwest::{Client, RequestBuilder, redirect};

use crate::store::{HeadsPage, LogPage, Position};
use crate::sync::Peer;
use crate::wire;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// For one request with its whole answer.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// No honest answer is larger. Bounds the memory a neighbour can occupy.
const MAX_ANSWER: usize = 256 * 1024;

pub struct HttpPeer {
    client: Client,
    base: String,
}

impl HttpPeer {
    /// `address` is the start of all paths, such as `http://192.0.2.1:8080`.
    pub fn new(address: &str) -> Result<Self> {
        let client = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            // A neighbour must not send this Hub to other addresses.
            .redirect(redirect::Policy::none())
            .no_proxy()
            .build()?;
        Ok(Self {
            client,
            base: format!("{}/crustline/v1", address.trim_end_matches('/')),
        })
    }

    pub async fn network(&self) -> Result<Network> {
        let request = self.client.get(format!("{}/info", self.base));
        read(request, wire::read_network).await
    }
}

impl Peer for HttpPeer {
    async fn log(&self, since: Option<Position>) -> Result<LogPage> {
        let mut url = format!("{}/sync/log", self.base);
        if let Some(Position { log_id, pos }) = since {
            url += &format!("?since={}:{pos}", hex::encode(log_id));
        }
        read(self.client.get(url), wire::read_log).await
    }

    async fn heads(&self, after: Option<(u8, u64)>) -> Result<HeadsPage> {
        let mut url = format!("{}/sync/heads", self.base);
        if let Some((section, row)) = after {
            url += &format!("?after={section}:{row}");
        }
        read(self.client.get(url), wire::read_heads).await
    }

    async fn fetch(&self, hashes: Vec<RecordHash>) -> Result<Vec<Vec<Vec<u8>>>> {
        let request = self
            .client
            .post(format!("{}/sync/fetch", self.base))
            .header("content-type", "application/cbor")
            .body(cbor::encode(&wire::write_hashes(&hashes)));
        read(request, wire::read_answers).await
    }
}

async fn read<T>(request: RequestBuilder, parse: impl FnOnce(&[u8]) -> Option<T>) -> Result<T> {
    let mut response = request.send().await?;
    // Unlike `error_for_status`, this also refuses redirects.
    let status = response.status();
    ensure!(status.is_success(), "the neighbour answered {status}");
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            body.len() + chunk.len() <= MAX_ANSWER,
            "the answer of the neighbour is too large"
        );
        body.extend_from_slice(&chunk);
    }
    parse(&body).context("the answer of the neighbour is malformed")
}
