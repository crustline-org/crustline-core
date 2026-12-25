//! The HTTP interface of a Hub, from the side of nodes and players.

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use crustline_core::cbor::{self, Value};
use crustline_core::record::{Network, Record, SubjectId};
use reqwest::{Client, RequestBuilder, StatusCode, redirect};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
/// Longest pause within an answer. Some networks let a connection start and
/// then stall it, which looks like a slow Hub.
const STALL_TIMEOUT: Duration = Duration::from_secs(4);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// Bounds the memory that a Hub can occupy with one answer.
const MAX_ANSWER: usize = 256 * 1024;
/// Bounds the work that a Hub can cause with a catalog that never ends.
const MAX_PAGES: usize = 2000;

pub struct HubClient {
    client: Client,
    address: String,
}

/// The records of one server, as returned by a Hub and not verified yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub identity: Vec<Vec<u8>>,
    pub announcements: Vec<Vec<u8>>,
}

impl HubClient {
    /// `address` is the start of all paths, such as `http://192.0.2.1:8080`.
    pub fn new(address: &str) -> Result<Self> {
        let client = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(STALL_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .redirect(redirect::Policy::none())
            .no_proxy()
            .build()?;
        Ok(Self {
            client,
            address: address.trim_end_matches('/').to_owned(),
        })
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub async fn network(&self) -> Result<Network> {
        // Later versions may add fields, so only the first one is looked at.
        let info = self
            .get("info", &[])
            .await?
            .context("the Hub has no info")?;
        let network = match info {
            Value::Map(fields) => fields.into_iter().next(),
            _ => None,
        };
        match network {
            Some((Value::Uint(0), Value::Bytes(network))) => {
                let network = network.try_into().ok().context(MALFORMED)?;
                Ok(Network(network))
            }
            _ => anyhow::bail!(MALFORMED),
        }
    }

    /// Publishes records and returns the result code of each.
    pub async fn publish(&self, records: &[&Record]) -> Result<Vec<String>> {
        let wires = records
            .iter()
            .map(|record| Value::Bytes(record.wire().to_vec()));
        let request = self
            .client
            .post(self.url("records"))
            .header("content-type", "application/cbor")
            .body(cbor::encode(&Value::Array(wires.collect())));
        let results = read(request).await?.context("the path is unknown")?;
        let results = items(results)?.into_iter().map(|result| match result {
            Value::Text(code) => Ok(code),
            _ => anyhow::bail!(MALFORMED),
        });
        let results = results.collect::<Result<Vec<_>>>()?;
        ensure!(results.len() == records.len(), MALFORMED);
        Ok(results)
    }

    /// The whole catalog, or the part that belongs to one game.
    pub async fn servers(&self, game: Option<&str>) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        let mut after = 0;
        for _ in 0..MAX_PAGES {
            let position = after.to_string();
            let mut query = vec![("after", position.as_str())];
            query.extend(game.map(|game| ("game", game)));
            let page = self.get("servers", &query).await?;
            let [servers, next] = fields(page.context("the Hub has no catalog")?)?;
            for server in items(servers)? {
                let mut wires = byte_strings(server)?;
                let announcement = wires.pop().context(MALFORMED)?;
                entries.push(Entry {
                    identity: wires,
                    announcements: vec![announcement],
                });
            }
            match next {
                Value::Null => return Ok(entries),
                Value::Uint(next) if next > after => after = next,
                _ => anyhow::bail!("the catalog of the Hub does not advance"),
            }
        }
        anyhow::bail!("the catalog of the Hub is too long")
    }

    /// What the Hub knows about one server. Empty if it knows nothing.
    pub async fn server(&self, id: SubjectId) -> Result<Entry> {
        let id = hex::encode(id.0);
        let Some(identity) = self.get(&format!("id/{id}"), &[]).await? else {
            return Ok(Entry::default());
        };
        let [inception, delegations, _disputed] = fields(identity)?;
        let Value::Bytes(inception) = inception else {
            anyhow::bail!(MALFORMED);
        };
        let mut identity = vec![inception];
        identity.extend(byte_strings(delegations)?);
        let page = self
            .get(&format!("records/server.announce/{id}"), &[])
            .await?;
        let [announcements, _next] = fields(page.context("the Hub serves no records")?)?;
        Ok(Entry {
            identity,
            announcements: byte_strings(announcements)?,
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}/crustline/v1/{path}", self.address)
    }

    /// `None` if the Hub answers that it does not have it.
    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Option<Value>> {
        read(self.client.get(self.url(path)).query(query)).await
    }
}

const MALFORMED: &str = "the answer of the Hub is malformed";

async fn read(request: RequestBuilder) -> Result<Option<Value>> {
    let mut response = request.send().await?;
    let status = response.status();
    if status == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    // Unlike `error_for_status`, this also refuses redirects.
    ensure!(status.is_success(), "the Hub answered {status}");
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            body.len() + chunk.len() <= MAX_ANSWER,
            "the answer of the Hub is too large"
        );
        body.extend_from_slice(&chunk);
    }
    let value = cbor::decode(&body).ok().context(MALFORMED)?;
    Ok(Some(value))
}

fn fields<const N: usize>(value: Value) -> Result<[Value; N]> {
    let Value::Map(entries) = value else {
        anyhow::bail!(MALFORMED);
    };
    let values: Vec<_> = (0..)
        .zip(entries)
        .filter(|(expected, (key, _))| *key == Value::Uint(*expected))
        .map(|(_, (_, value))| value)
        .take(N)
        .collect();
    values.try_into().ok().context(MALFORMED)
}

fn items(value: Value) -> Result<Vec<Value>> {
    match value {
        Value::Array(items) => Ok(items),
        _ => anyhow::bail!(MALFORMED),
    }
}

fn byte_strings(value: Value) -> Result<Vec<Vec<u8>>> {
    let items = items(value)?.into_iter().map(|item| match item {
        Value::Bytes(bytes) => Ok(bytes),
        _ => anyhow::bail!(MALFORMED),
    });
    items.collect()
}
