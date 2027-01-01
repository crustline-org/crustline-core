//! Reads another Hub over HTTP.

use anyhow::{Context, Result};
use crustline_core::cbor::{self, Value};
use crustline_core::picture::{Picture, PictureHash, Size};
use crustline_core::record::{Network, RecordHash, SubjectId};
use crustline_net::hub::{HubAddress, HubConnector};

use crate::store::{HeadsPage, LogPage, Position, Scope};
use crate::sync::Peer;
use crate::wire;

pub struct HttpPeer {
    hub: HubConnector,
    /// The games to ask for, or `None` for everything.
    games: Option<String>,
}

impl HttpPeer {
    pub fn new(address: HubAddress, network: Network) -> Self {
        Self::with_connector(HubConnector::new(address, network), &Scope::default())
    }

    /// Asks only for what a Hub with this scope stores.
    pub fn with_connector(hub: HubConnector, scope: &Scope) -> Self {
        Self {
            hub,
            games: wire::write_games(scope),
        }
    }

    pub fn address(&self) -> &HubAddress {
        self.hub.address()
    }

    /// The identity that the Hub has proven, or the one it has to prove.
    pub fn id(&self) -> Option<SubjectId> {
        self.hub.id()
    }

    pub async fn network(&self) -> Result<Network> {
        self.get("info", Vec::new(), wire::read_network).await
    }

    /// Other Hubs that this one has seen: for each, the records that prove its
    /// announcement.
    pub async fn hubs(&self) -> Result<Vec<Vec<Vec<u8>>>> {
        self.get("hubs", Vec::new(), wire::read_answers).await
    }

    /// Publishes records. Whether the Hub keeps them is up to it.
    pub async fn publish(&self, wires: Vec<Vec<u8>>) -> Result<()> {
        let wires = wires.into_iter().map(Value::Bytes).collect();
        let body = cbor::encode(&Value::Array(wires));
        self.hub.post("records", body).await.map(drop)
    }

    /// `None` if the Hub does not have it, or gives something else. It may be
    /// too large for its use, which the store checks.
    pub async fn picture(&self, hash: PictureHash) -> Result<Option<Picture>> {
        self.hub.picture(hash, Size::Screen).await
    }

    /// The approved list, if the Hub carries one. Not verified.
    pub async fn approved(&self) -> Result<Option<Vec<u8>>> {
        self.hub.get("approved", &[]).await
    }

    async fn get<T>(
        &self,
        path: &str,
        query: Vec<(&str, String)>,
        parse: impl FnOnce(&[u8]) -> Option<T>,
    ) -> Result<T> {
        let query: Vec<_> = query
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        read(self.hub.get(path, &query).await?, parse)
    }

    /// Older Hubs do not know `games` and answer with everything, which is
    /// more to read but not wrong.
    fn with_games(&self, first: Option<(&'static str, String)>) -> Vec<(&'static str, String)> {
        let games = self.games.clone().map(|games| ("games", games));
        first.into_iter().chain(games).collect()
    }
}

impl Peer for HttpPeer {
    async fn scope(&self) -> Result<Scope> {
        self.get("info", Vec::new(), wire::read_scope).await
    }

    async fn log(&self, since: Option<Position>) -> Result<LogPage> {
        let since = since
            .map(|Position { log_id, pos }| ("since", format!("{}:{pos}", hex::encode(log_id))));
        self.get("sync/log", self.with_games(since), wire::read_log)
            .await
    }

    async fn heads(&self, after: Option<(u8, u64)>) -> Result<HeadsPage> {
        let after = after.map(|(section, row)| ("after", format!("{section}:{row}")));
        self.get("sync/heads", self.with_games(after), wire::read_heads)
            .await
    }

    async fn fetch(&self, hashes: Vec<RecordHash>) -> Result<Vec<Vec<Vec<u8>>>> {
        let body = cbor::encode(&wire::write_hashes(&hashes));
        read(self.hub.post("sync/fetch", body).await?, wire::read_answers)
    }
}

fn read<T>(answer: Option<Vec<u8>>, parse: impl FnOnce(&[u8]) -> Option<T>) -> Result<T> {
    let body = answer.context("the neighbour does not support this request")?;
    parse(&body).context("the answer of the neighbour is malformed")
}
