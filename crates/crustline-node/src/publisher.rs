//! Announces the server to several Hubs, independently of each other.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, ensure};
use crustline_client::finder::{Finder, Search};
use crustline_client::hub::HubClient;
use crustline_core::announcement::{Announcement, Endpoint, Kind};
use crustline_core::picture::Picture;
use crustline_core::profile::JoinScreen;
use crustline_core::project::Project;
use crustline_core::record::{Record, SubjectId};
use crustline_net::failure::LastFailure;
use crustline_net::identity::LocalIdentity;
use crustline_net::reach::Outcome;
use crustline_net::system_clock;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::hub_state::{HubBoard, HubKey, Reach};
use crate::status::{Reports, Status, changed};

/// How the node announces a server.
#[derive(Clone)]
pub struct Schedule {
    /// Between two announcements. Much shorter than their lifetime.
    pub renewal: Duration,
    /// The least time between two announcements. Every change reaches all Hubs,
    /// so a busy server must not announce each player who comes or goes.
    pub spacing: Duration,
    /// The same if players have to connect to another address, such as after a
    /// relay has failed.
    pub move_spacing: Duration,
    /// Before the next attempt with a Hub that could not be reached.
    pub retry: Duration,
    /// How long a Hub may fail before the node looks for another one.
    pub patience: Duration,
    /// Between two searches for Hubs, while there are too few.
    pub search: Duration,
    /// For the withdrawal when the node stops.
    pub farewell: Duration,
    /// Between two questions to a Hub whether it can reach the server, while
    /// it can.
    pub check: Duration,
    /// The same while it cannot, so that the owner soon sees that a change has
    /// helped.
    pub recheck: Duration,
    /// Between two questions while the Hub is still trying.
    pub poll: Duration,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            renewal: Duration::from_secs(5 * 60),
            spacing: Duration::from_secs(60),
            move_spacing: Duration::from_secs(5),
            retry: Duration::from_secs(15),
            patience: Duration::from_secs(5 * 60),
            search: Duration::from_secs(5 * 60),
            farewell: Duration::from_secs(5),
            check: Duration::from_secs(5 * 60),
            recheck: Duration::from_secs(60),
            poll: Duration::from_secs(2),
        }
    }
}

/// Where the server is announced.
pub struct Destinations {
    /// Stay even if they fail.
    pub chosen: Vec<HubClient>,
    /// How to find more. `None` announces the server only to the chosen Hubs.
    pub search: Option<HubSearch>,
    /// Those that the records name. Every Hub gets them.
    pub pictures: Arc<[Picture]>,
    /// Shows how each Hub has answered.
    pub board: Arc<HubBoard>,
}

pub struct HubSearch {
    pub finder: Finder,
    /// How many Hubs should show the server, with those that were chosen.
    pub wanted: usize,
}

/// What the server says less often than its announcement.
#[derive(Clone, Debug, Default)]
pub struct Details {
    /// The one that the server leads.
    pub project: Option<Project>,
    /// Counts only if `has_join_screen` is set in the announcement.
    pub join_screen: Option<JoinScreen>,
}

/// How old a record of [`Details`] may be before it is signed again.
const DETAILS_RENEWAL_MS: u64 = 24 * 3_600_000;

type Batch = Arc<Vec<Record>>;

/// Announces the server until `stop` completes, then withdraws it from the
/// catalogs. The name and the players come from `reports`. While there is no
/// report, the server is not in the catalogs.
pub async fn run(
    identity: &mut LocalIdentity,
    announcement: &Announcement,
    details: &Details,
    mut reports: Reports,
    destinations: Destinations,
    schedule: Schedule,
    stop: impl Future<Output = ()>,
) -> Result<()> {
    // The node may have stopped without a farewell and got another game.
    let old_game = identity.last_game().map(String::from);
    let mut old_game = old_game.filter(|game| *game != announcement.game);
    let (sender, receiver) = watch::channel(Batch::default());
    let mut tasks = JoinSet::new();
    let Destinations {
        chosen,
        search,
        pictures,
        board,
    } = destinations;
    let server = identity.id();
    let mut keys = Vec::new();
    for hub in &chosen {
        let delivery = Delivery {
            hub: hub.clone(),
            server,
            batches: receiver.clone(),
            schedule: schedule.clone(),
            pictures: pictures.clone(),
            key: board.add(hub.address().to_string(), false),
            board: board.clone(),
        };
        keys.push(delivery.key);
        tasks.spawn(async move { delivery.run(None).await });
    }
    if let Some(HubSearch { finder, wanted }) = search {
        let search = KeptHubs {
            finder,
            wanted,
            server,
            game: announcement.game.clone(),
            chosen: chosen.into_iter().zip(keys).collect(),
            found: Vec::new(),
            batches: receiver.clone(),
            pictures,
            board,
            schedule: schedule.clone(),
        };
        tasks.spawn(search.run());
    }
    drop(receiver);
    // What the Hubs were told last, and when.
    let mut told: Option<Status> = None;
    let mut told_at: Option<Instant> = None;
    let mut details = SignedDetails {
        details,
        game: &announcement.game,
        records: Vec::new(),
        ts: 0,
    };
    tokio::pin!(stop);
    loop {
        let status = reports.borrow_and_update().clone();
        let pause = schedule.pause(told.as_ref(), status.as_ref());
        let is_needed = status.is_some() || told.is_some();
        let due = told_at.map_or_else(Instant::now, |time| time + pause);
        tokio::select! {
            () = &mut stop => break,
            () = changed(&mut reports) => continue,
            () = tokio::time::sleep_until(due), if is_needed => {}
        }
        let is_first = told_at.is_none();
        let signed = sign(identity, announcement, status.as_ref(), &mut old_game);
        let signed = signed.and_then(|mut records| {
            // The announcement stays the last one, see `listed_until`.
            let before = records.len() - 1;
            records.splice(before..before, details.records(identity)?);
            Ok(records)
        });
        match signed {
            Ok(records) => {
                drop(sender.send(batch(identity, records)));
                told = status;
            }
            // Such as a clock that is wrong, which the owner should see at once.
            Err(error) if is_first => return Err(error),
            Err(error) => eprintln!("cannot renew the announcement: {error:#}"),
        }
        told_at = Some(Instant::now());
    }
    if told_at.is_some() {
        let farewell = identity.withdraw(&announcement.game, system_clock())?;
        sender.send(batch(identity, vec![farewell]))?;
    }
    // Each task ends after it has delivered the last batch.
    drop(sender);
    let farewell = async { while tasks.join_next().await.is_some() {} };
    if tokio::time::timeout(schedule.farewell, farewell)
        .await
        .is_err()
    {
        eprintln!("a Hub was not told that the server stops; it will notice within 15 minutes");
    }
    Ok(())
}

impl Schedule {
    /// How long after the last announcement the next one follows.
    fn pause(&self, told: Option<&Status>, status: Option<&Status>) -> Duration {
        if status == told {
            self.renewal
        } else if endpoints_of(status) == endpoints_of(told) {
            self.spacing
        } else {
            self.move_spacing
        }
    }
}

fn endpoints_of(status: Option<&Status>) -> &[Endpoint] {
    status.map_or(&[], |status| &status.endpoints)
}

struct SignedDetails<'a> {
    details: &'a Details,
    game: &'a str,
    records: Vec<Record>,
    /// When they were signed.
    ts: u64,
}

impl SignedDetails<'_> {
    /// Signed again long before they end, but not with each announcement, because
    /// every new version goes to all Hubs.
    fn records(&mut self, identity: &mut LocalIdentity) -> Result<Vec<Record>> {
        let now = system_clock();
        if now >= self.ts + DETAILS_RENEWAL_MS {
            let mut records = Vec::new();
            if let Some(project) = &self.details.project {
                records.push(identity.announce_project(project, now)?);
            }
            if let Some(screen) = &self.details.join_screen {
                records.push(identity.announce_join_screen(self.game, screen, now)?);
            }
            (self.records, self.ts) = (records, now);
        }
        Ok(self.records.clone())
    }
}

/// Signs what the Hubs should know now.
fn sign(
    identity: &mut LocalIdentity,
    announcement: &Announcement,
    status: Option<&Status>,
    old_game: &mut Option<String>,
) -> Result<Vec<Record>> {
    let mut records = Vec::new();
    if let Some(game) = old_game.as_ref() {
        records.push(identity.withdraw(game, system_clock())?);
    }
    records.push(match status {
        Some(status) => {
            let endpoints = [&announcement.endpoints[..], &status.endpoints].concat();
            ensure_hidden(&endpoints)?;
            let announcement = Announcement {
                name: status.name.clone(),
                players: status.players,
                max_players: status.max_players,
                queue: status.queue,
                compat: status.compat.clone(),
                endpoints,
                ..announcement.clone()
            };
            identity.announce(&announcement, system_clock())?
        }
        None => identity.withdraw(&announcement.game, system_clock())?,
    });
    *old_game = None;
    Ok(records)
}

/// Players of a server behind a relay must not learn its own address. Checked
/// before every signature, because an address that was published stays known.
fn ensure_hidden(endpoints: &[Endpoint]) -> Result<()> {
    let is_direct = |endpoint: &&Endpoint| endpoint.kind == Kind::Direct;
    let direct = endpoints.iter().filter(is_direct).count();
    ensure!(
        direct == 0 || direct == endpoints.len(),
        "a server behind a relay must not announce its own address"
    );
    Ok(())
}

/// Adds what a Hub needs to verify the records.
fn batch(identity: &LocalIdentity, records: Vec<Record>) -> Batch {
    let proof = identity.records().into_iter().cloned();
    Arc::new(proof.chain(records).collect())
}

/// Announces the server to one Hub.
struct Delivery {
    hub: HubClient,
    server: SubjectId,
    batches: watch::Receiver<Batch>,
    schedule: Schedule,
    pictures: Arc<[Picture]>,
    board: Arc<HubBoard>,
    key: HubKey,
}

impl Delivery {
    /// Delivers each new batch, and repeats one that failed until there is a
    /// newer one. Ends after the last batch, or when the Hub has failed for
    /// longer than `patience`.
    async fn run(mut self, patience: Option<Duration>) {
        let address = self.hub.address();
        let mut was_delivered = false;
        let mut last_failure = LastFailure::default();
        let mut last_picture_failure = LastFailure::default();
        let mut last_success = Instant::now();
        let mut next_check = Instant::now();
        loop {
            let batch = self.batches.borrow_and_update().clone();
            if batch.is_empty() {
                // The game has not answered yet.
                if self.batches.changed().await.is_err() {
                    return;
                }
                last_success = Instant::now();
                continue;
            }
            let result = deliver(&self.hub, &batch).await;
            let now = system_clock();
            let is_delivered = result.is_ok();
            match result {
                Ok(()) => {
                    last_failure.end();
                    if !was_delivered {
                        println!("{address}: announced");
                    }
                    let proven = self.hub.proven_address();
                    self.board
                        .accepted(self.key, proven, listed_until(&batch), now);
                }
                Err(error) => {
                    let failure = format!("{error:#}");
                    if last_failure.is_news(&failure) {
                        eprintln!("{address}: {failure}");
                    }
                    self.board.failed(self.key, failure, now);
                }
            }
            was_delivered = is_delivered;
            if is_delivered {
                // A withdrawn server is not checked.
                let is_listed = listed_until(&batch).is_some();
                if is_listed {
                    // The server is in the catalog with or without its pictures.
                    match self.hub.give_pictures(&self.pictures).await {
                        Ok(()) => drop(last_picture_failure.end()),
                        Err(error) => {
                            let failure = format!("cannot give the pictures: {error:#}");
                            if last_picture_failure.is_news(&failure) {
                                eprintln!("{address}: {failure}");
                            }
                        }
                    }
                }
                tokio::select! {
                    result = self.batches.changed() => if result.is_err() {
                        return;
                    },
                    () = check(
                        &self.hub,
                        self.server,
                        &self.board,
                        self.key,
                        &self.schedule,
                        &mut next_check,
                    ), if is_listed => {}
                }
                last_success = Instant::now();
            } else if patience.is_some_and(|patience| last_success.elapsed() > patience) {
                return;
            } else {
                tokio::select! {
                    () = tokio::time::sleep(self.schedule.retry) => {}
                    result = self.batches.changed() => if result.is_err() {
                        // The last batch gets as many attempts as time permits.
                        tokio::time::sleep(self.schedule.retry.min(Duration::from_secs(1))).await;
                    },
                }
            }
        }
    }
}

/// Keeps so many Hubs that the server stays visible when some disappear.
struct KeptHubs {
    finder: Finder,
    wanted: usize,
    server: SubjectId,
    game: String,
    chosen: Vec<(HubClient, HubKey)>,
    found: Vec<(HubClient, HubKey)>,
    batches: watch::Receiver<Batch>,
    pictures: Arc<[Picture]>,
    board: Arc<HubBoard>,
    schedule: Schedule,
}

impl KeptHubs {
    async fn run(mut self) {
        let mut tasks = JoinSet::new();
        let mut batches = self.batches.clone();
        let ended = async { while batches.changed().await.is_ok() {} };
        tokio::pin!(ended);
        // Shorter at first, because a new Hub does not know others yet.
        let mut pause = self.schedule.retry;
        loop {
            tokio::select! {
                () = &mut ended => break,
                () = self.search(&mut tasks) => {}
            }
            tokio::select! {
                () = &mut ended => break,
                () = tokio::time::sleep(pause) => {
                    pause = (2 * pause).min(self.schedule.search);
                }
                Some(Ok(lost)) = tasks.join_next() => {
                    self.forget(lost);
                    pause = self.schedule.retry;
                }
            }
        }
        // They still deliver the last batch.
        while tasks.join_next().await.is_some() {}
    }

    /// Finds Hubs if there are too few, and announces the server to them.
    async fn search(&mut self, tasks: &mut JoinSet<HubKey>) {
        if let Err(error) = self.try_search(tasks).await {
            eprintln!("cannot look for other Hubs: {error:#}");
        }
    }

    async fn try_search(&mut self, tasks: &mut JoinSet<HubKey>) -> Result<()> {
        let present = self.chosen.iter().chain(&self.found);
        let present: Vec<_> = present.map(|(hub, _)| hub.clone()).collect();
        self.finder.remember(&present)?;
        // A chosen Hub that is gone does not count, but may come back.
        let patience = self.schedule.patience.as_millis() as u64;
        let limit = system_clock().saturating_sub(patience);
        let is_there = |(_, key): &&(HubClient, HubKey)| !self.board.has_failed_since(*key, limit);
        let count = self.chosen.iter().filter(is_there).count() + self.found.len();
        let search = Search {
            present: &present,
            game: Some(&self.game),
            wanted: self.wanted.saturating_sub(count),
            ..Search::default()
        };
        if search.wanted == 0 && self.finder.knows_few() {
            // A reserve for the day when all present Hubs are gone.
            return self.finder.learn(&present, Vec::new()).await;
        }
        for hub in self.finder.find(search).await? {
            let key = self.board.add(hub.address().to_string(), true);
            let delivery = Delivery {
                hub: hub.clone(),
                server: self.server,
                batches: self.batches.clone(),
                schedule: self.schedule.clone(),
                pictures: self.pictures.clone(),
                board: self.board.clone(),
                key,
            };
            let patience = self.schedule.patience;
            tasks.spawn(async move {
                delivery.run(Some(patience)).await;
                key
            });
            self.found.push((hub, key));
        }
        Ok(())
    }

    fn forget(&mut self, lost: HubKey) {
        self.board.remove(lost);
        for (hub, _) in self.found.extract_if(.., |(_, key)| *key == lost) {
            println!("{}: replaced", hub.address());
            self.finder.avoid(hub.address());
        }
    }
}

/// When the announcement in a batch ends. A withdrawal is always the last
/// record.
fn listed_until(batch: &[Record]) -> Option<u64> {
    let last = batch.last().filter(|record| !record.is_deletion())?;
    Some(last.expires())
}

/// How often a Hub is asked again while it is still trying.
const MAX_POLLS: usize = 30;

/// Asks the Hub again and again whether it can reach the server. Does not end,
/// and can be stopped at any time. `next` is when to ask the next time.
async fn check(
    hub: &HubClient,
    server: SubjectId,
    board: &HubBoard,
    key: HubKey,
    schedule: &Schedule,
    next: &mut Instant,
) {
    loop {
        tokio::time::sleep_until(*next).await;
        let is_well = ask(hub, server, board, key, schedule).await;
        let pause = if is_well {
            schedule.check
        } else {
            schedule.recheck
        };
        *next = Instant::now() + pause;
    }
}

/// Returns whether there is nothing that the owner could improve.
async fn ask(
    hub: &HubClient,
    server: SubjectId,
    board: &HubBoard,
    key: HubKey,
    schedule: &Schedule,
) -> bool {
    for _ in 0..MAX_POLLS {
        // Older Hubs do not know the question. If a Hub does not answer, the
        // next announcement shows it.
        let Ok(Some(report)) = hub.reach(server).await else {
            return true;
        };
        let Some(checked) = report.checked else {
            tokio::time::sleep(schedule.poll).await;
            continue;
        };
        let is_failure =
            |outcome: Outcome| outcome.is_conclusive() && outcome != Outcome::Reachable;
        let has_failed = checked.iter().any(|address| is_failure(address.outcome));
        let reach = Reach {
            time: system_clock(),
            observed: report.observed,
            checked: checked.clone(),
        };
        if board.reached(key, reach) {
            for address in &checked {
                let (host, port) = (address.host.escape_debug(), address.port);
                let outcome = address.outcome.as_str();
                println!("{}: {host}:{port} from outside: {outcome}", hub.address());
            }
        }
        return !has_failed;
    }
    true
}

async fn deliver(hub: &HubClient, batch: &[Record]) -> Result<()> {
    let results = hub.publish(&batch.iter().collect::<Vec<_>>()).await?;
    let refused = results
        .iter()
        .find(|code| !matches!(code.as_str(), "accepted" | "duplicate"));
    ensure!(
        refused.is_none(),
        "the Hub refused a record: {}",
        refused.map_or("", String::as_str).escape_debug()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use crustline_core::announcement::{Purpose, Transport};

    use super::*;

    #[test]
    fn a_new_address_does_not_wait_as_long_as_a_new_player() {
        let status = |players, ports: &[u16]| Status {
            players,
            endpoints: ports
                .iter()
                .map(|port| Endpoint {
                    kind: Kind::Relay,
                    purpose: Purpose::Node,
                    transport: Transport::Tcp,
                    host: "relay.example".into(),
                    port: *port,
                    priority: 0,
                })
                .collect(),
            ..Status::default()
        };
        let schedule = Schedule::default();
        let told = status(1, &[7000]);
        let pause = |status: Option<Status>| schedule.pause(Some(&told), status.as_ref());
        assert_eq!(pause(Some(told.clone())), schedule.renewal);
        assert_eq!(pause(Some(status(2, &[7000]))), schedule.spacing);
        let both = status(1, &[7000, 7100]);
        assert_eq!(pause(Some(both)), schedule.move_spacing);
        assert_eq!(pause(None), schedule.move_spacing);
    }
}
