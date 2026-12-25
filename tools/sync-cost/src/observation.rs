//! What arrives at a Hub, and when.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use anyhow::Result;
use crustline_core::record::RecordHash;
use crustline_hub::client::HttpPeer;
use crustline_hub::store::Header;
use crustline_hub::sync::Peer;

use crate::hub::list;
use crate::server::now;

pub fn seconds(milliseconds: u64) -> String {
    if milliseconds == NEVER {
        return "never".into();
    }
    format!("{:.1} s", milliseconds as f64 / 1e3)
}

/// The delay of a record that did not arrive.
pub const NEVER: u64 = u64::MAX;

/// `values` are sorted.
pub fn percentile(values: &[u64], percent: usize) -> String {
    let index = (values.len() * percent).div_ceil(100).saturating_sub(1);
    values.get(index).copied().map_or("none".into(), seconds)
}

/// What was seen in the log of one Hub.
#[derive(Default)]
pub struct Observation {
    /// When each record arrived, in Unix milliseconds.
    pub arrivals: HashMap<RecordHash, u64>,
    newest: HashMap<(String, [u8; 32]), Version>,
    /// How often a record was replaced by an older version.
    pub older: usize,
}

/// Generation and time.
type Version = (u64, u64);

impl Observation {
    fn add(&mut self, headers: Vec<Header>) {
        let now = now();
        for header in headers {
            self.arrivals.entry(header.hash).or_insert(now);
            if header.evidence {
                continue;
            }
            let version = (header.generation, header.ts);
            let key = (header.kind, header.subject.0);
            let newest = self.newest.entry(key).or_insert(version);
            if version < *newest {
                self.older += 1;
            }
            *newest = version;
        }
    }
}

/// Follows the log of a Hub directly, without a link, until the Hub stops.
pub async fn observe(
    peer: &HttpPeer,
    observation: &Mutex<Observation>,
    pause: Duration,
) -> Result<()> {
    loop {
        let mut position = peer.log(None).await?.position;
        let mut present = list(peer).await?;
        // A record replaced meanwhile can be in the list twice.
        present.sort_by_key(|header| (header.generation, header.ts));
        observation.lock().unwrap().add(present);
        loop {
            let page = peer.log(Some(position)).await?;
            if page.reset {
                // After a crash, a Hub starts a new log once it has recovered.
                break;
            }
            position = page.position;
            observation.lock().unwrap().add(page.headers);
            if !page.more {
                tokio::time::sleep(pause).await;
            }
        }
    }
}

#[derive(Clone)]
pub struct Published {
    pub hash: RecordHash,
    pub at: u64,
    pub hub: usize,
}

/// When the first of these versions arrived.
pub fn first_arrival(observation: &Observation, versions: &[Published]) -> Option<u64> {
    let arrivals = versions.iter();
    let arrivals = arrivals.filter_map(|record| observation.arrivals.get(&record.hash));
    arrivals.min().copied()
}
