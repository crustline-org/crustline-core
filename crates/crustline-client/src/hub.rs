//! The HTTP interface of a Hub, from the side of nodes and players.

use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use crustline_core::Code;
use crustline_core::cbor::{self, Value};
use crustline_core::picture::{Picture, PictureHash, Size};
use crustline_core::record::{Network, Record, SubjectId};
use crustline_core::verifier::Verifier;
use crustline_core::{announcement, profile};
use crustline_net::hub::{HubAddress, HubConnector};
use crustline_net::reach::{self, Report};
use crustline_net::system_clock;

/// Bounds the work that a Hub can cause with a catalog that never ends.
const MAX_PAGES: usize = 2000;

/// Copies share one connection.
#[derive(Clone)]
pub struct HubClient {
    connector: Arc<HubConnector>,
    network: Network,
}

/// The records of one server, as returned by a Hub and not verified yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub identity: Vec<Vec<u8>>,
    /// Also its profile, or the record of the project that the server leads.
    pub announcements: Vec<Vec<u8>>,
}

impl HubClient {
    pub fn new(address: HubAddress, network: Network) -> Self {
        Self::with_connector(HubConnector::new(address, network), network)
    }

    pub fn with_connector(connector: HubConnector, network: Network) -> Self {
        Self {
            connector: Arc::new(connector),
            network,
        }
    }

    pub fn address(&self) -> &HubAddress {
        self.connector.address()
    }

    /// The identity that the Hub has proven, or the one it has to prove.
    pub fn id(&self) -> Option<SubjectId> {
        self.connector.id()
    }

    /// The address with the HubID, after the Hub has proven its identity.
    pub fn proven_address(&self) -> Option<HubAddress> {
        let id = self.connector.proven_id()?;
        Some(self.address().clone().with_id(id))
    }

    /// The games whose servers the Hub stores, or `None` for all games.
    pub async fn games(&self) -> Result<Option<Vec<Vec<u8>>>> {
        let info = self.get("info", &[]).await?;
        let Value::Map(fields) = info.context(MALFORMED)? else {
            anyhow::bail!(MALFORMED);
        };
        // Older Hubs do not say it, because they store all games.
        let games = fields.into_iter().find(|(key, _)| *key == Value::Uint(4));
        match games {
            None | Some((_, Value::Null)) => Ok(None),
            Some((_, games)) => byte_strings(games).map(Some),
        }
    }

    /// Other Hubs that this one has seen: for each, the records that prove its
    /// announcement. Not verified.
    pub async fn hubs(&self) -> Result<Vec<Vec<Vec<u8>>>> {
        let hubs = self.get("hubs", &[]).await?;
        let hubs = items(hubs.context("the Hub names no others")?)?;
        hubs.into_iter().map(byte_strings).collect()
    }

    /// Publishes records and returns the result code of each.
    pub async fn publish(&self, records: &[&Record]) -> Result<Vec<String>> {
        let wires = records
            .iter()
            .map(|record| Value::Bytes(record.wire().to_vec()));
        let body = cbor::encode(&Value::Array(wires.collect()));
        let answer = self.connector.post("records", body).await?;
        let results = decode(&answer.context("the path is unknown")?)?;
        let results = items(results)?.into_iter().map(|result| match result {
            Value::Text(code) => Ok(code),
            _ => anyhow::bail!(MALFORMED),
        });
        let results = results.collect::<Result<Vec<_>>>()?;
        ensure!(results.len() == records.len(), MALFORMED);
        Ok(results)
    }

    /// Asks whether the Hub can reach the addresses that a server has announced
    /// to it. `None` if the Hub does not know the server or the question.
    pub async fn reach(&self, server: SubjectId) -> Result<Option<Report>> {
        let body = cbor::encode(&Value::Array(vec![Value::Bytes(server.0.into())]));
        let Some(answer) = self.connector.post(reach::PATH, body).await? else {
            return Ok(None);
        };
        let report = Report::from_value(decode(&answer)?);
        report.context(MALFORMED).map(Some)
    }

    /// Gives the Hub those of the pictures that it lacks. It wants only pictures
    /// that a record published before names. Older Hubs want none.
    pub async fn give_pictures(&self, pictures: &[Picture]) -> Result<()> {
        if pictures.is_empty() {
            return Ok(());
        }
        let hashes = pictures.iter().map(|picture| picture.hash().0.into());
        let body = cbor::encode(&Value::Array(hashes.map(Value::Bytes).collect()));
        let Some(answer) = self.connector.post("pictures/wanted", body).await? else {
            return Ok(());
        };
        let wanted = byte_strings(decode(&answer)?)?;
        for picture in pictures {
            if wanted.iter().any(|hash| *hash == picture.hash().0) {
                let body = cbor::encode(&Value::Bytes(picture.bytes().to_vec()));
                self.connector.post("pictures", body).await?;
            }
        }
        Ok(())
    }

    /// The list of servers that the owner of a launcher has signed, if the Hub carries
    /// one. Not verified.
    pub async fn approved(&self) -> Result<Option<Vec<u8>>> {
        self.connector.get("approved", &[]).await
    }

    /// Gives the Hub a newer list, and returns its answer. `None` if it carries none.
    pub async fn give_approved(&self, file: &[u8]) -> Result<Option<String>> {
        let body = cbor::encode(&Value::Bytes(file.into()));
        let Some(answer) = self.connector.post("approved", body).await? else {
            return Ok(None);
        };
        match decode(&answer)? {
            Value::Text(code) => Ok(Some(code)),
            _ => anyhow::bail!(MALFORMED),
        }
    }

    /// `None` if the Hub does not have the picture. Another one may.
    pub async fn picture(&self, hash: PictureHash, size: Size) -> Result<Option<Picture>> {
        self.connector.picture(hash, size).await
    }

    /// Delivers the catalog, or the part that belongs to one game, page by page.
    pub async fn servers(&self, game: Option<&str>, deliver: impl FnMut(Vec<Entry>)) -> Result<()> {
        let is_there = self.pages("servers", game, deliver).await?;
        ensure!(is_there, "the Hub has no catalog");
        Ok(())
    }

    /// Delivers the records of projects in the same way. Older Hubs have none.
    pub async fn projects(
        &self,
        game: Option<&str>,
        deliver: impl FnMut(Vec<Entry>),
    ) -> Result<()> {
        self.pages("projects", game, deliver).await.map(drop)
    }

    /// Returns whether the Hub knows the path.
    async fn pages(
        &self,
        path: &str,
        game: Option<&str>,
        mut deliver: impl FnMut(Vec<Entry>),
    ) -> Result<bool> {
        let mut after = 0;
        for _ in 0..MAX_PAGES {
            let position = after.to_string();
            let mut query = vec![("after", position.as_str())];
            query.extend(game.map(|game| ("game", game)));
            let Some(page) = self.get(path, &query).await? else {
                return Ok(false);
            };
            let [servers, next] = fields(page)?;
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
                Value::Null => return Ok(true),
                Value::Uint(next) if next > after => after = next,
                _ => anyhow::bail!("the catalog of the Hub does not advance"),
            }
        }
        anyhow::bail!("the catalog of the Hub is too long")
    }

    /// What the Hub knows about one server. Empty if it knows nothing.
    pub async fn server(&self, id: SubjectId) -> Result<Entry> {
        self.read_consistently(id, &[announcement::KIND]).await
    }

    /// The same with the profile, which says how the server looks while a player
    /// waits to come in.
    pub async fn server_with_profile(&self, id: SubjectId) -> Result<Entry> {
        let kinds = [announcement::KIND, profile::KIND];
        self.read_consistently(id, &kinds).await
    }

    async fn read_consistently(&self, id: SubjectId, kinds: &[&str]) -> Result<Entry> {
        let entry = self.read_server(id, kinds).await?;
        if self.is_consistent(&entry) {
            return Ok(entry);
        }
        self.read_server(id, kinds).await
    }

    /// Reads the identity first and the announcements after it. If the server
    /// replaces its key in between, the new key is missing from the result.
    fn is_consistent(&self, entry: &Entry) -> bool {
        let mut verifier = Verifier::new(self.network);
        let now = system_clock();
        for wire in &entry.identity {
            let _ = verifier.process(wire, now);
        }
        let mut announcements = entry.announcements.iter();
        announcements.all(|wire| !matches!(verifier.process(wire, now), Err(Code::BadChain)))
    }

    async fn read_server(&self, id: SubjectId, kinds: &[&str]) -> Result<Entry> {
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
        let mut announcements = Vec::new();
        for kind in kinds {
            let page = self.get(&format!("records/{kind}/{id}"), &[]).await?;
            let [records, _next] = fields(page.context("the Hub serves no records")?)?;
            announcements.extend(byte_strings(records)?);
        }
        Ok(Entry {
            identity,
            announcements,
        })
    }

    /// `None` if the Hub answers that it does not have it.
    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Option<Value>> {
        let answer = self.connector.get(path, query).await?;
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
