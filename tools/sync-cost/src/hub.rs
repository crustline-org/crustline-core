//! Hubs that run as separate processes.

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use crustline_core::cbor::{self, Value};
use crustline_core::record::Record;
use crustline_hub::client::HttpPeer;
use crustline_hub::http::MAX_BATCH;
use crustline_hub::store::Header;
use crustline_hub::sync::Peer;
use crustline_net::hub::HubConnector;
use crustline_net::identity::{LocalIdentity, new_entropy};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

use crate::NETWORK;
use crate::server::now;

const PATIENCE: Duration = Duration::from_secs(120);

/// Stops when dropped, without a chance to save anything.
pub struct RunningHub {
    _process: Child,
    pub address: String,
    pub peer: HttpPeer,
}

impl RunningHub {
    pub async fn start(
        program: &Path,
        database: &Path,
        neighbours: &[String],
        interval: Duration,
    ) -> Result<Self> {
        let identity = database.with_extension("identity");
        if !identity.exists() {
            LocalIdentity::create(&identity, NETWORK, &new_entropy()?, now())?;
        }
        let mut command = Command::new(program);
        command
            .arg("--database")
            .arg(database)
            .args(["--listen", "127.0.0.1:0", "--sync-interval"])
            .arg(interval.as_secs().to_string())
            .arg("--identity")
            .arg(&identity)
            .arg("--plain-http")
            // Only the chosen links are measured.
            .args(["--neighbours", "0"])
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        for neighbour in neighbours {
            command.args(["--peer", neighbour]);
        }
        let mut process = command.spawn().context("cannot start the Hub")?;
        let output = process.stdout.take().context("the output is captured")?;
        let line = BufReader::new(output).lines().next_line().await?;
        let address = line
            .as_deref()
            .and_then(|line| line.strip_prefix("listening on "))
            .context("the Hub did not start")?
            .to_owned();
        Ok(Self {
            _process: process,
            peer: HttpPeer::new(address.parse()?, NETWORK),
            address,
        })
    }

    pub async fn publish(&self, records: &[Record]) -> Result<()> {
        let hub = HubConnector::new(self.address.parse()?, NETWORK);
        for batch in records.chunks(MAX_BATCH) {
            let wires = batch
                .iter()
                .map(|record| Value::Bytes(record.wire().to_vec()));
            let body = cbor::encode(&Value::Array(wires.collect()));
            let answer = hub.post("records", body).await?;
            let answer = answer.and_then(|answer| cbor::decode(&answer).ok());
            let Some(Value::Array(results)) = answer else {
                bail!("the answer of the Hub is malformed");
            };
            let good = [Value::text("accepted"), Value::text("equivocated")];
            ensure!(
                results.len() == batch.len() && results.iter().all(|result| good.contains(result)),
                "the Hub refused a record: {results:?}"
            );
        }
        Ok(())
    }

    /// Waits until the Hub has made so many changes.
    pub async fn wait_for(&self, changes: u64) -> Result<()> {
        let start = Instant::now();
        while self.peer.log(None).await?.position.pos < changes {
            ensure!(start.elapsed() < PATIENCE, "the records do not arrive");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    }
}

/// All headers of a Hub, in an order that does not depend on the Hub.
pub async fn list(peer: &HttpPeer) -> Result<Vec<Header>> {
    let mut headers = Vec::new();
    let mut after = None;
    loop {
        let page = peer.heads(after).await?;
        headers.extend(page.headers);
        after = page.next;
        if after.is_none() {
            headers.sort_by_key(|header| header.hash);
            return Ok(headers);
        }
    }
}
