//! Two Hubs on different machines. One of them runs here, together with the
//! simulated servers. The other one may be stopped at any time, and its servers
//! then publish here.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use crustline_core::record::Record;
use crustline_hub::client::HttpPeer;
use crustline_net::hub::{HubAddress, HubConnector};
use tokio::sync::mpsc;

use crate::NETWORK;
use crate::hub::{RunningHub, list, publish};
use crate::observation::{Observation, Published, first_arrival, observe, percentile, seconds};
use crate::proxy::{Link, bytes};
use crate::server::{Server, now};

pub struct Scale {
    servers: usize,
    /// All periods are multiples of this.
    minute: Duration,
    minutes: u32,
}

pub const REAL: Scale = Scale {
    servers: 2_000,
    minute: Duration::from_secs(60),
    minutes: 26,
};
/// Shows only whether the Hubs converge.
pub const QUICK: Scale = Scale {
    servers: 200,
    minute: Duration::from_secs(1),
    minutes: 26,
};

const HERE: usize = 0;
const THERE: usize = 1;
/// Batches of announcements in a minute.
const TICKS: u32 = 20;
/// In minutes, from the plan.
const RENEWAL: u32 = 5;
/// How long to wait for the other Hub at the start and at the end.
const PATIENCE: Duration = Duration::from_secs(10 * 60);

/// `listen` is where the Hub here is reached from the other machine, and
/// `there` is where the other one listens, as HOST:PORT.
pub async fn run(program: &Path, listen: &str, there: &str, scale: &Scale) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let link = Link::start(Duration::ZERO).await?;
    link.lead_to(there);
    let relay = link.address.replace("http://", "https://");
    let database = dir.path().join("here.db");
    let hub = RunningHub::start_public(program, &database, listen, &relay, scale.minute).await?;
    let addresses: [HubAddress; 2] = [hub.address.parse()?, format!("https://{there}").parse()?];
    let connectors = addresses.each_ref().map(connector);
    let peers = addresses.map(|address| Arc::new(HttpPeer::new(address, NETWORK)));

    println!("waiting for the Hub at {there}");
    let start = Instant::now();
    while let Err(error) = connectors[THERE].get("info", &[]).await {
        ensure!(
            start.elapsed() < PATIENCE,
            "the other Hub does not answer: {error:#}"
        );
        tokio::time::sleep(scale.minute / 12).await;
    }
    println!("round trip: {}", round_trip(&connectors[THERE]).await?);

    let shared = Arc::new(Shared::default());
    for (index, peer) in peers.iter().enumerate() {
        let (peer, shared) = (peer.clone(), shared.clone());
        let pause = scale.minute / 60;
        tokio::spawn(async move { shared.follow(index, &peer, pause).await });
    }
    let (sender, batches) = mpsc::unbounded_channel();
    let publisher = tokio::spawn(shared.clone().publish(connectors, batches, scale.minute));

    let mut servers: Vec<_> = (0..scale.servers).map(Server::new).collect();
    let mut identities: [Vec<(usize, Record)>; 2] = Default::default();
    for (index, server) in servers.iter().enumerate() {
        let records = [server.inception(), server.delegation()];
        identities[home(index)].extend(records.map(|record| (index, record)));
    }
    let count = identities.iter().map(Vec::len).sum();
    send(&sender, identities)?;
    // Everything published at once would distort the delays.
    let start = Instant::now();
    while !shared.has_taken(count) || !are_equal(&peers).await {
        ensure!(!publisher.is_finished(), "the publisher has failed");
        ensure!(
            start.elapsed() < PATIENCE,
            "the Hubs did not exchange the identities"
        );
        tokio::time::sleep(scale.minute / 60).await;
    }

    let tick = scale.minute / TICKS;
    let renewal = (RENEWAL * TICKS) as usize;
    let start = Instant::now();
    let started = now();
    link.take_traffic();
    for number in 0..scale.minutes * TICKS {
        ensure!(!publisher.is_finished(), "the publisher has failed");
        tokio::time::sleep_until((start + tick * number).into()).await;
        let mut batches: [Vec<(usize, Record)>; 2] = Default::default();
        let due = servers
            .iter_mut()
            .enumerate()
            .skip(number as usize % renewal);
        for (index, server) in due.step_by(renewal) {
            batches[home(index)].push((index, server.announce()?));
        }
        send(&sender, batches)?;
    }
    let ended = now();
    let traffic = link.take_traffic();
    drop(sender);
    publisher.await?;

    // No more records, so that both Hubs can reach the same state.
    let start = Instant::now();
    let lists = loop {
        tokio::time::sleep(scale.minute).await;
        let lists = tokio::try_join!(list(&peers[HERE]), list(&peers[THERE]));
        let is_late = start.elapsed() > PATIENCE.min(20 * scale.minute);
        match lists {
            Ok(lists) if lists.0 == lists.1 || is_late => break lists,
            Err(error) if is_late => return Err(error).context("the other Hub is gone"),
            _ => {}
        }
    };
    println!(
        "published {} records",
        shared.published.lock().unwrap().len()
    );
    println!(
        "reading the other Hub cost {} per minute, with TLS",
        bytes((traffic.received + traffic.sent) / u64::from(scale.minutes))
    );
    let missing = shared.report(started, ended, scale);
    ensure!(lists.0 == lists.1, "the Hubs hold different records");
    let refused = shared.refused.load(Ordering::Relaxed);
    ensure!(refused == 0, "{refused} records were not published");
    ensure!(missing == 0, "{missing} records did not arrive");
    println!("Both Hubs hold the same {} records.", lists.0.len());
    Ok(())
}

async fn are_equal(hubs: &[Arc<HttpPeer>; 2]) -> bool {
    let lists = tokio::try_join!(list(&hubs[HERE]), list(&hubs[THERE]));
    lists.is_ok_and(|(here, there)| here == there)
}

/// Where a server publishes. Half of each batch goes to each Hub.
fn home(index: usize) -> usize {
    (index / (RENEWAL * TICKS) as usize + index) % 2
}

fn connector(address: &HubAddress) -> HubConnector {
    HubConnector::new(address.clone(), NETWORK)
}

async fn round_trip(hub: &HubConnector) -> Result<String> {
    let mut times = Vec::new();
    for _ in 0..9 {
        let start = Instant::now();
        hub.get("info", &[]).await?;
        times.push(start.elapsed());
    }
    times.sort();
    Ok(format!("{} ms", times[times.len() / 2].as_millis()))
}

/// For each Hub, the records with the numbers of their servers.
type Batches = [Vec<(usize, Record)>; 2];

fn send(sender: &mpsc::UnboundedSender<Batches>, batches: Batches) -> Result<()> {
    sender
        .send(batches)
        .ok()
        .context("the publisher has failed")
}

/// One time without the other Hub, in Unix milliseconds.
#[derive(Clone, Copy)]
struct Outage {
    from: u64,
    /// `None` while it lasts.
    to: Option<u64>,
}

#[derive(Default)]
struct Shared {
    observations: [Mutex<Observation>; 2],
    /// With the number of the server, from the oldest to the newest.
    published: Mutex<Vec<(usize, Published)>>,
    outages: Mutex<Vec<Outage>>,
    /// Records that no Hub took.
    refused: AtomicUsize,
}

impl Shared {
    /// Follows the log of a Hub, and notes when the Hub is gone.
    async fn follow(&self, index: usize, peer: &HttpPeer, pause: Duration) {
        loop {
            // Ends only with an error.
            let _ = observe(peer, &self.observations[index], pause).await;
            if index == THERE {
                let from = now();
                self.outages.lock().unwrap().push(Outage { from, to: None });
            }
            while list(peer).await.is_err() {
                tokio::time::sleep(pause).await;
            }
            if let Some(outage) = self.outages.lock().unwrap().last_mut()
                && index == THERE
            {
                outage.to = Some(now());
            }
        }
    }

    /// What the other Hub does not take goes to the one here.
    async fn publish(
        self: Arc<Self>,
        hubs: [HubConnector; 2],
        mut batches: mpsc::UnboundedReceiver<Batches>,
        minute: Duration,
    ) {
        let mut avoid_until = Instant::now();
        while let Some([mut here, there]) = batches.recv().await {
            if Instant::now() >= avoid_until {
                let sent = now();
                match publish(&hubs[THERE], there.iter().map(|(_, record)| record)).await {
                    Ok(()) => self.note(&there, THERE, sent),
                    Err(error) => {
                        println!("publishing to the other Hub failed: {error:#}");
                        avoid_until = Instant::now() + minute / 2;
                        here.extend(there);
                    }
                }
            } else {
                here.extend(there);
            }
            let sent = now();
            match publish(&hubs[HERE], here.iter().map(|(_, record)| record)).await {
                Ok(()) => self.note(&here, HERE, sent),
                Err(error) => {
                    println!("publishing here failed: {error:#}");
                    self.refused.fetch_add(here.len(), Ordering::Relaxed);
                }
            }
        }
    }

    /// Whether the publisher is done with so many records.
    fn has_taken(&self, count: usize) -> bool {
        let published = self.published.lock().unwrap().len();
        published + self.refused.load(Ordering::Relaxed) >= count
    }

    fn note(&self, records: &[(usize, Record)], hub: usize, at: u64) {
        let records = records.iter().map(|(server, record)| {
            let hash = record.hash();
            (*server, Published { hash, at, hub })
        });
        self.published.lock().unwrap().extend(records);
    }

    /// Prints the delays. Returns how many current records are missing.
    fn report(&self, started: u64, ended: u64, scale: &Scale) -> usize {
        let minute = scale.minute.as_millis() as u64;
        let outages = self.outages.lock().unwrap().clone();
        let published = self.published.lock().unwrap();
        // Identities come before the start.
        let mut histories = vec![Vec::new(); scale.servers];
        for (server, record) in published.iter().filter(|(_, record)| record.at >= started) {
            histories[*server].push(record.clone());
        }
        let is_steady = |at: u64| {
            let is_disturbed = |outage: &Outage| {
                let end = outage.to.unwrap_or(ended) + 3 * minute;
                (outage.from.saturating_sub(2 * minute)..end).contains(&at)
            };
            at < ended && !outages.iter().any(is_disturbed)
        };

        println!("\n| Delay in steady state | median | 95% | longest | records |");
        println!("|---|---:|---:|---:|---:|");
        for (from, name) in [(HERE, "to the other Hub"), (THERE, "from the other Hub")] {
            let observation = self.observations[1 - from].lock().unwrap();
            let mut delays = Vec::new();
            for history in &histories {
                for (index, record) in history.iter().enumerate() {
                    if record.hub == from && is_steady(record.at) {
                        let arrival = first_arrival(&observation, &history[index..]);
                        delays.push(arrival.map_or(u64::MAX, |at| at.saturating_sub(record.at)));
                    }
                }
            }
            delays.sort_unstable();
            let [median, most, longest] = [50, 95, 100].map(|part| percentile(&delays, part));
            println!(
                "| {name} | {median} | {most} | {longest} | {} |",
                delays.len()
            );
        }

        let observation = self.observations[THERE].lock().unwrap();
        for outage in &outages {
            let Some(end) = outage.to else {
                continue;
            };
            let mut slowest = 0;
            for history in &histories {
                let known = history.partition_point(|record| record.at < end);
                if let Some(newest) = known.checked_sub(1) {
                    let arrival = first_arrival(&observation, &history[newest..]);
                    slowest = slowest.max(arrival.map_or(u64::MAX, |at| at.saturating_sub(end)));
                }
            }
            println!(
                "\nThe other Hub was gone for {} and had caught up after {}.",
                seconds(end - outage.from),
                seconds(slowest)
            );
        }
        drop(observation);
        let lost = |observation: &Mutex<Observation>| {
            let observation = observation.lock().unwrap();
            let newest = histories
                .iter()
                .filter_map(|history| history.last_chunk::<1>());
            newest
                .filter(|record| first_arrival(&observation, &record[..]).is_none())
                .count()
        };
        self.observations.iter().map(lost).sum()
    }
}
