//! The HTTP interface of a Hub, from the side of nodes and players.

use anyhow::{Context, Result, ensure};
use crustline_core::cbor::{self, Value};
use crustline_core::record::{Network, Record, SubjectId};
use crustline_net::hub::{HubAddress, HubConnector};

/// Bounds the work that a Hub can cause with a catalog that never ends.
const MAX_PAGES: usize = 2000;

pub struct HubClient(HubConnector);

/// The records of one server, as returned by a Hub and not verified yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub identity: Vec<Vec<u8>>,
    pub announcements: Vec<Vec<u8>>,
}

impl HubClient {
    pub fn new(address: HubAddress, network: Network) -> Self {
        Self(HubConnector::new(address, network))
    }

    pub fn address(&self) -> &HubAddress {
        self.0.address()
    }

    /// The identity that the Hub has proven, or the one it has to prove.
    pub async fn id(&self) -> Option<SubjectId> {
        self.0.id().await
    }

    /// Publishes records and returns the result code of each.
    pub async fn publish(&self, records: &[&Record]) -> Result<Vec<String>> {
        let wires = records
            .iter()
            .map(|record| Value::Bytes(record.wire().to_vec()));
        let body = cbor::encode(&Value::Array(wires.collect()));
        let answer = self.0.post("records", body).await?;
        let results = decode(&answer.context("the path is unknown")?)?;
        let results = items(results)?.into_iter().map(|result| match result {
            Value::Text(code) => Ok(code),
            _ => anyhow::bail!(MALFORMED),
        });
        let results = results.collect::<Result<Vec<_>>>()?;
        ensure!(results.len() == records.len(), MALFORMED);
        Ok(results)
    }

    /// Delivers the catalog, or the part that belongs to one game, page by page.
    pub async fn servers(
        &self,
        game: Option<&str>,
        mut deliver: impl FnMut(Vec<Entry>),
    ) -> Result<()> {
        let mut after = 0;
        for _ in 0..MAX_PAGES {
            let position = after.to_string();
            let mut query = vec![("after", position.as_str())];
            query.extend(game.map(|game| ("game", game)));
            let page = self.get("servers", &query).await?;
            let [servers, next] = fields(page.context("the Hub has no catalog")?)?;
            let mut entries = Vec::new();
            for server in items(servers)? {
                let mut wires = byte_strings(server)?;
                let announcement = wires.pop().context(MALFORMED)?;
                entries.push(Entry {
                    identity: wires,
                    announcements: vec![announcement],
                });
            }
            deliver(entries);
            match next {
                Value::Null => return Ok(()),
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

    /// `None` if the Hub answers that it does not have it.
    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Option<Value>> {
        let answer = self.0.get(path, query).await?;
        answer.as_deref().map(decode).transpose()
    }
}

const MALFORMED: &str = "the answer of the Hub is malformed";

fn decode(body: &[u8]) -> Result<Value> {
    cbor::decode(body).ok().context(MALFORMED)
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
