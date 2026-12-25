//! Reads another Hub over HTTP.

use anyhow::{Context, Result};
use crustline_core::cbor;
use crustline_core::record::{Network, RecordHash};
use crustline_net::hub::{HubAddress, HubConnector};

use crate::store::{HeadsPage, LogPage, Position};
use crate::sync::Peer;
use crate::wire;

pub struct HttpPeer(HubConnector);

impl HttpPeer {
    pub fn new(address: HubAddress, network: Network) -> Self {
        Self(HubConnector::new(address, network))
    }

    pub async fn network(&self) -> Result<Network> {
        self.get("info", &[], wire::read_network).await
    }

    async fn get<T>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        parse: impl FnOnce(&[u8]) -> Option<T>,
    ) -> Result<T> {
        read(self.0.get(path, query).await?, parse)
    }
}

impl Peer for HttpPeer {
    async fn log(&self, since: Option<Position>) -> Result<LogPage> {
        let since = since.map(|Position { log_id, pos }| format!("{}:{pos}", hex::encode(log_id)));
        let query: Vec<_> = since
            .iter()
            .map(|since| ("since", since.as_str()))
            .collect();
        self.get("sync/log", &query, wire::read_log).await
    }

    async fn heads(&self, after: Option<(u8, u64)>) -> Result<HeadsPage> {
        let after = after.map(|(section, row)| format!("{section}:{row}"));
        let query: Vec<_> = after
            .iter()
            .map(|after| ("after", after.as_str()))
            .collect();
        self.get("sync/heads", &query, wire::read_heads).await
    }

    async fn fetch(&self, hashes: Vec<RecordHash>) -> Result<Vec<Vec<Vec<u8>>>> {
        let body = cbor::encode(&wire::write_hashes(&hashes));
        read(self.0.post("sync/fetch", body).await?, wire::read_answers)
    }
}

fn read<T>(answer: Option<Vec<u8>>, parse: impl FnOnce(&[u8]) -> Option<T>) -> Result<T> {
    let body = answer.context("the neighbour does not support synchronization")?;
    parse(&body).context("the answer of the neighbour is malformed")
}
