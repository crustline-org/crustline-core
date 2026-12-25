//! Compares two methods on the same records: Hubs that rely on the change log
//! alone, and Hubs that also compare all headers regularly.
//!
//! Each method gets its own chain of three Hubs, A - B - C, in which
//! neighbours read each other. Servers publish to one Hub each. The
//! connection between B and C breaks for a while, and C crashes once.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use crustline_core::record::{Record, RecordHash};
use crustline_hub::client::HttpPeer;
use crustline_hub::store::Header;
use crustline_hub::sync::Peer;
use tokio::task::AbortHandle;

use crate::NETWORK;
use crate::hub::{RunningHub, list};
use crate::proxy::{Link, Traffic, bytes};
use crate::server::{Server, now};

pub struct Scale {
    servers: usize,
    /// All periods of the plan are multiples of this.
    minute: Duration,
    /// For one direction of a link.
    delay: Duration,
}

pub const REAL: Scale = Scale {
    servers: 10_000,
    minute: Duration::from_secs(60),
    delay: Duration::from_millis(50),
};
/// Shows in under a minute whether the Hubs converge. Its times and its
/// traffic mean nothing.
pub const QUICK: Scale = Scale {
    servers: 600,
    minute: Duration::from_secs(1),
    delay: Duration::from_millis(1),
};

const METHODS: [&str; 2] = ["Log only", "Log and comparison"];
const HUBS: usize = 3;
const C: usize = 2;
/// Who reads whom.
const LINKS: [(usize, usize); 4] = [(1, 0), (0, 1), (2, 1), (1, 2)];
/// The links between B and C.
const BREAKING: [usize; 2] = [2, 3];

/// Batches of announcements in a minute.
const TICKS: u32 = 20;
/// In minutes, from the plan.
const RENEWAL: u32 = 5;
const COMPARISON: u32 = 10;

/// Runs both methods and prints the results. Fails if a property is violated.
pub async fn run(program: &Path, scale: &Scale) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut chains = Vec::new();
    for (method, _) in METHODS.iter().enumerate() {
        chains.push(Chain::new(program, &dir.path().join(method.to_string()), scale).await?);
    }
    let mut run = Run::new(chains, scale);
    run.start().await?;

    run.pass(RENEWAL).await?;
    run.take_traffic();

    let steady_start = now();
    run.pass(COMPARISON - 2).await?;
    // Later records may not arrive before the break.
    let steady_end = now();
    run.pass(2).await?;
    let steady = run.take_traffic();

    run.set_connected(false);
    run.pass(7).await?;
    let pairs = run.publish_unusual_records().await?;
    run.pass(3).await?;
    run.take_traffic();
    run.set_connected(true);
    let rejoined = now();
    run.pass(3).await?;
    let after_break = run.take_traffic();
    let mut violations = run.find_missing_evidence(&pairs).await?;

    for chain in &mut run.chains {
        chain.crash_c();
    }
    run.pass(2).await?;
    run.take_traffic();
    for chain in &mut run.chains {
        chain.start_hub(C).await?;
    }
    let returned = now();
    run.pass(3).await?;
    let after_crash = run.take_traffic();

    // No more records, so that all Hubs can reach the same state.
    tokio::time::sleep(3 * scale.minute).await;
    violations.extend(run.find_differences().await?);

    println!(
        "\n| Steady state, {COMPARISON} minutes | {} | {} |",
        METHODS[0], METHODS[1]
    );
    println!("|---|---|---|");
    let per_minute = |traffic: &[Traffic]| {
        let total: u64 = traffic.iter().map(|link| link.received + link.sent).sum();
        bytes(total / LINKS.len() as u64 / u64::from(COMPARISON))
    };
    print_row(
        "Traffic per link and minute",
        steady.iter().map(|chain| per_minute(chain)),
    );
    print_row(
        "Comparisons on all links",
        steady.iter().map(|chain| comparisons(chain)),
    );
    for distance in 1..HUBS {
        let delays: Vec<_> = (0..METHODS.len())
            .map(|method| run.delays(method, distance, steady_start, steady_end))
            .collect();
        for (name, percent) in [("median", 50), ("95%", 95), ("longest", 100)] {
            let name = format!("Delay over {distance} link(s), {name}");
            print_row(
                &name,
                delays.iter().map(|delays| percentile(delays, percent)),
            );
        }
    }
    for (event, start, traffic) in [
        ("After the break", rejoined, &after_break),
        ("After the crash", returned, &after_crash),
    ] {
        println!(
            "\n| {event} | {} | {} |\n|---|---|---|",
            METHODS[0], METHODS[1]
        );
        let mut caught_up = Vec::new();
        for (method, name) in METHODS.iter().enumerate() {
            let (time, missing) = run.catch_up(method, start);
            if missing > 0 {
                violations.push(format!("{name}: {event}, {missing} records are missing"));
            }
            caught_up.push(seconds(time));
        }
        print_row("Everything missed has arrived", caught_up);
        let traffic = traffic.iter().map(|chain| BREAKING.map(|link| chain[link]));
        let traffic: Vec<_> = traffic.collect();
        let sum = |links: &[Traffic; 2]| links.iter().map(|link| link.received + link.sent).sum();
        print_row(
            "Traffic between B and C, 3 minutes",
            traffic.iter().map(|links| bytes(sum(links))),
        );
        print_row(
            "Comparisons between B and C",
            traffic.iter().map(|links| comparisons(links)),
        );
    }
    violations.extend(run.find_older_versions());
    println!("\nPublished {} records.", run.published());
    for violation in &violations {
        println!("VIOLATION: {violation}");
    }
    ensure!(violations.is_empty(), "a property was violated");
    println!("All Hubs of a chain hold the same records, and nothing was lost.");
    Ok(())
}

fn print_row(name: &str, values: impl IntoIterator<Item = String>) {
    let values: Vec<_> = values.into_iter().collect();
    println!("| {name} | {} |", values.join(" | "));
}

fn comparisons(links: &[Traffic]) -> String {
    let count: u64 = links.iter().map(|link| link.comparisons).sum();
    count.to_string()
}

fn seconds(milliseconds: u64) -> String {
    if milliseconds == NEVER {
        return "never".into();
    }
    format!("{:.1} s", milliseconds as f64 / 1e3)
}

/// The delay of a record that did not arrive.
const NEVER: u64 = u64::MAX;

/// `values` are sorted.
fn percentile(values: &[u64], percent: usize) -> String {
    let index = (values.len() * percent).div_ceil(100).saturating_sub(1);
    values.get(index).copied().map_or("none".into(), seconds)
}

/// Three Hubs in a row.
struct Chain<'a> {
    program: &'a Path,
    dir: std::path::PathBuf,
    minute: Duration,
    hubs: Vec<Option<RunningHub>>,
    links: Vec<Link>,
    observations: Vec<Arc<Mutex<Observation>>>,
    observers: Vec<Option<AbortHandle>>,
}

impl<'a> Chain<'a> {
    async fn new(program: &'a Path, dir: &Path, scale: &Scale) -> Result<Self> {
        std::fs::create_dir(dir)?;
        let mut links = Vec::new();
        for _ in LINKS {
            links.push(Link::start(scale.delay).await?);
        }
        Ok(Self {
            program,
            dir: dir.to_owned(),
            minute: scale.minute,
            hubs: (0..HUBS).map(|_| None).collect(),
            links,
            observations: (0..HUBS).map(|_| Arc::default()).collect(),
            observers: vec![None; HUBS],
        })
    }

    async fn start_hub(&mut self, index: usize) -> Result<()> {
        let links = || LINKS.iter().zip(&self.links);
        let neighbours: Vec<_> = links()
            .filter(|((reader, _), _)| *reader == index)
            .map(|(_, link)| link.address.clone())
            .collect();
        let database = self.dir.join(format!("{index}.db"));
        let hub = RunningHub::start(self.program, &database, &neighbours, self.minute).await?;
        for (_, link) in links().filter(|((_, source), _)| *source == index) {
            link.lead_to(&hub.address);
        }
        let peer = HttpPeer::new(hub.address.parse()?, NETWORK);
        let observation = self.observations[index].clone();
        let pause = self.minute / 300;
        let observer = tokio::spawn(async move { observe(&peer, &observation, pause).await });
        self.observers[index] = Some(observer.abort_handle());
        self.hubs[index] = Some(hub);
        Ok(())
    }

    /// Kills the process, so that it cannot save anything.
    fn crash_c(&mut self) {
        if let Some(observer) = self.observers[C].take() {
            observer.abort();
        }
        self.hubs[C] = None;
    }

    fn running(&self) -> impl Iterator<Item = (usize, &RunningHub)> {
        let hubs = self.hubs.iter().enumerate();
        hubs.filter_map(|(index, hub)| Some((index, hub.as_ref()?)))
    }
}

/// What was seen in the log of one Hub.
#[derive(Default)]
struct Observation {
    /// When each record arrived, in Unix milliseconds.
    arrivals: HashMap<RecordHash, u64>,
    newest: HashMap<(String, [u8; 32]), Version>,
    /// How often a record was replaced by an older version.
    older: usize,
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
async fn observe(peer: &HttpPeer, observation: &Mutex<Observation>, pause: Duration) -> Result<()> {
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

struct Published {
    hash: RecordHash,
    at: u64,
    hub: usize,
}

struct Participant {
    server: Server,
    /// The Hub it publishes to.
    home: usize,
    is_active: bool,
    /// All versions, from the oldest to the newest.
    delegations: Vec<Published>,
    announcements: Vec<Published>,
}

impl Participant {
    fn histories(&self) -> [&Vec<Published>; 2] {
        [&self.delegations, &self.announcements]
    }
}

struct Run<'a> {
    scale: &'a Scale,
    chains: Vec<Chain<'a>>,
    participants: Vec<Participant>,
    tick: u32,
    start: Instant,
}

impl<'a> Run<'a> {
    fn new(chains: Vec<Chain<'a>>, scale: &'a Scale) -> Self {
        let participants = (0..scale.servers).map(|index| Participant {
            server: Server::new(index),
            home: index % HUBS,
            is_active: true,
            delegations: Vec::new(),
            announcements: Vec::new(),
        });
        Self {
            scale,
            chains,
            participants: participants.collect(),
            tick: 0,
            start: Instant::now(),
        }
    }

    /// Starts the Hubs, a third of a minute apart, so that they do not read
    /// each other all at the same moment. Then publishes all identities.
    async fn start(&mut self) -> Result<()> {
        for index in 0..HUBS {
            for chain in &mut self.chains {
                chain.start_hub(index).await?;
            }
            tokio::time::sleep(self.scale.minute / HUBS as u32).await;
        }
        let mut batches: [Vec<Record>; HUBS] = Default::default();
        for participant in &mut self.participants {
            let delegation = participant.server.delegation();
            participant
                .delegations
                .push(published(&delegation, participant.home));
            batches[participant.home].extend([participant.server.inception(), delegation]);
        }
        self.publish(batches).await?;
        self.start = Instant::now();
        Ok(())
    }

    /// Lets servers renew their announcements for so many minutes.
    async fn pass(&mut self, minutes: u32) -> Result<()> {
        let tick = self.scale.minute / TICKS;
        for _ in 0..minutes * TICKS {
            tokio::time::sleep_until((self.start + tick * self.tick).into()).await;
            let mut batches: [Vec<Record>; HUBS] = Default::default();
            let is_c_running = self.chains[0].hubs[C].is_some();
            let renewal = (RENEWAL * TICKS) as usize;
            let due = self
                .participants
                .iter_mut()
                .skip(self.tick as usize % renewal);
            for participant in due.step_by(renewal).filter(|server| server.is_active) {
                // While C is down, its servers publish to B.
                let hub = match participant.home {
                    C if !is_c_running => 1,
                    home => home,
                };
                let record = participant.server.announce()?;
                participant.announcements.push(published(&record, hub));
                batches[hub].push(record);
            }
            self.publish(batches).await?;
            self.demand_comparisons();
            self.tick += 1;
        }
        let late = self.start.elapsed().saturating_sub(tick * self.tick);
        ensure!(late < self.scale.minute / 4, "this machine is too slow");
        // The last batch belongs to the time that has passed.
        tokio::time::sleep_until((self.start + tick * self.tick).into()).await;
        Ok(())
    }

    async fn publish(&self, batches: [Vec<Record>; HUBS]) -> Result<()> {
        let publish = async |chain: &Chain| {
            for (index, hub) in chain.running() {
                hub.publish(&batches[index]).await?;
            }
            anyhow::Ok(())
        };
        tokio::try_join!(publish(&self.chains[0]), publish(&self.chains[1]))?;
        Ok(())
    }

    /// In the second chain, each link compares everything every 10 minutes.
    /// The links take turns.
    fn demand_comparisons(&self) {
        let period = COMPARISON * TICKS;
        for (index, link) in (0..).zip(&self.chains[1].links) {
            let first = RENEWAL * TICKS + index * period / LINKS.len() as u32;
            if self.tick >= first && (self.tick - first).is_multiple_of(period) {
                link.compare_next(self.scale.minute / 4);
            }
        }
    }

    fn set_connected(&self, is_connected: bool) {
        for chain in &self.chains {
            for index in BREAKING {
                chain.links[index].set_open(is_connected);
            }
        }
    }

    /// Publishes what the log could lose most easily, all to C while it is cut
    /// off: servers that moved from A to C with a new key delegation, servers
    /// of C that left, and servers of A that contradicted themselves. Returns
    /// the hashes of the contradictions.
    async fn publish_unusual_records(&mut self) -> Result<Vec<RecordHash>> {
        let count = self.scale.servers / 100;
        let mut batches: [Vec<Record>; HUBS] = Default::default();
        let mut pairs = Vec::new();
        let of_a = self
            .participants
            .iter_mut()
            .filter(|server| server.home == 0);
        for (index, participant) in of_a.take(2 * count).enumerate() {
            let server = &mut participant.server;
            if index < count {
                participant.home = C;
                let delegation = server.renew_delegation();
                let announcement = server.announce()?;
                participant.delegations.push(published(&delegation, C));
                participant.announcements.push(published(&announcement, C));
                batches[C].extend([delegation, announcement]);
            } else {
                let pair = server.contradict()?;
                pairs.extend(pair.iter().map(Record::hash));
                batches[C].extend(pair);
                // The newer version could hide the pair, so all Hubs get it.
                let newer = server.announce()?;
                participant.announcements.push(published(&newer, 0));
                batches[0].push(newer.clone());
                batches[C].push(newer);
            }
        }
        let of_c = self
            .participants
            .iter_mut()
            .filter(|server| server.home == C);
        let of_c = of_c.filter(|server| server.delegations.len() == 1);
        for participant in of_c.take(count) {
            participant.is_active = false;
            let record = participant.server.withdraw()?;
            participant.announcements.push(published(&record, C));
            batches[C].push(record);
        }
        self.publish(batches).await?;
        Ok(pairs)
    }

    /// For each chain, for each link.
    fn take_traffic(&self) -> Vec<Vec<Traffic>> {
        let chains = self.chains.iter();
        let take = |chain: &Chain| chain.links.iter().map(Link::take_traffic).collect();
        chains.map(take).collect()
    }

    fn published(&self) -> usize {
        let histories = self.participants.iter().flat_map(Participant::histories);
        histories.map(Vec::len).sum()
    }

    /// How long announcements took to reach the Hubs at this distance, sorted.
    /// A newer version counts as well.
    fn delays(&self, method: usize, distance: usize, from: u64, to: u64) -> Vec<u64> {
        let mut delays = Vec::new();
        for (hub, observation) in self.chains[method].observations.iter().enumerate() {
            let observation = observation.lock().unwrap();
            for participant in &self.participants {
                let history = &participant.announcements;
                for (index, record) in history.iter().enumerate() {
                    if (from..to).contains(&record.at) && record.hub.abs_diff(hub) == distance {
                        let arrival = first_arrival(&observation, &history[index..]);
                        delays.push(arrival.map_or(NEVER, |time| time.saturating_sub(record.at)));
                    }
                }
            }
        }
        delays.sort_unstable();
        delays
    }

    /// How long after a moment all Hubs had everything published before it,
    /// and how many records never arrived.
    fn catch_up(&self, method: usize, moment: u64) -> (u64, usize) {
        let mut longest = 0;
        let mut missing = 0;
        for observation in &self.chains[method].observations {
            let observation = observation.lock().unwrap();
            for history in self.participants.iter().flat_map(Participant::histories) {
                let known = history.partition_point(|record| record.at < moment);
                let Some(newest) = known.checked_sub(1) else {
                    continue;
                };
                match first_arrival(&observation, &history[newest..]) {
                    Some(arrival) => longest = longest.max(arrival.saturating_sub(moment)),
                    None => missing += 1,
                }
            }
        }
        (longest, missing)
    }

    async fn find_missing_evidence(&self, pairs: &[RecordHash]) -> Result<Vec<String>> {
        let mut violations = Vec::new();
        for (chain, method) in self.chains.iter().zip(METHODS) {
            for (index, hub) in chain.running() {
                let headers = list(&hub.peer).await?.into_iter();
                let evidence: HashSet<_> = headers
                    .filter(|header| header.evidence)
                    .map(|header| header.hash.0)
                    .collect();
                let missing = pairs.iter().filter(|hash| !evidence.contains(&hash.0));
                let missing = missing.count();
                if missing > 0 {
                    violations.push(format!(
                        "{method}: Hub {index} misses {missing} contradictions"
                    ));
                }
            }
        }
        Ok(violations)
    }

    /// Compares the Hubs with each other and with what was published.
    async fn find_differences(&self) -> Result<Vec<String>> {
        let mut violations = Vec::new();
        for (chain, method) in self.chains.iter().zip(METHODS) {
            let mut lists = Vec::new();
            for (_, hub) in chain.running() {
                lists.push(list(&hub.peer).await?);
            }
            if lists.iter().any(|list| *list != lists[0]) {
                violations.push(format!("{method}: the Hubs hold different records"));
            }
            let present: HashSet<_> = lists[0].iter().map(|header| header.hash.0).collect();
            let active = self.participants.iter().filter(|server| server.is_active);
            let newest = active
                .flat_map(Participant::histories)
                .filter_map(|history| history.last());
            let missing = newest.filter(|record| !present.contains(&record.hash.0));
            let missing = missing.count();
            if missing > 0 {
                violations.push(format!("{method}: {missing} current records are missing"));
            }
            println!("{method}: {} headers in each Hub at the end", present.len());
        }
        Ok(violations)
    }

    fn find_older_versions(&self) -> Vec<String> {
        let mut violations = Vec::new();
        for (chain, method) in self.chains.iter().zip(METHODS) {
            for (index, observation) in chain.observations.iter().enumerate() {
                let older = observation.lock().unwrap().older;
                if older > 0 {
                    violations.push(format!("{method}: Hub {index} went back {older} times"));
                }
            }
        }
        violations
    }
}

/// When the first of these versions arrived.
fn first_arrival(observation: &Observation, versions: &[Published]) -> Option<u64> {
    let arrivals = versions.iter();
    let arrivals = arrivals.filter_map(|record| observation.arrivals.get(&record.hash));
    arrivals.min().copied()
}

fn published(record: &Record, hub: usize) -> Published {
    Published {
        hash: record.hash(),
        at: now(),
        hub,
    }
}
