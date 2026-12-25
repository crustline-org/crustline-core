mod common;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::Result;
use common::{DAY, MINUTE, NET, NOW, Server};
use crustline_core::cbor::Value;
use crustline_core::record::{Record, RecordHash};
use crustline_hub::http::Hub;
use crustline_hub::store::{HeadsPage, LogPage, Position, Scope, State, Store};
use crustline_hub::sync::{Peer, pull};

const KIND: &str = "server.announce";

/// A Hub whose clock the test controls.
#[derive(Clone)]
struct TestHub {
    name: &'static str,
    hub: Arc<Hub>,
    clock: Arc<AtomicU64>,
}

impl TestHub {
    fn new(name: &'static str) -> Self {
        Self::with(name, Store::in_memory(NET).unwrap())
    }

    fn open(name: &'static str, path: &Path) -> Self {
        Self::with(name, Store::open(path, NET).unwrap())
    }

    fn with(name: &'static str, store: Store) -> Self {
        let clock = Arc::new(AtomicU64::new(NOW));
        let reading = clock.clone();
        let hub = Arc::new(Hub::new(store, move || reading.load(Ordering::Relaxed)));
        Self { name, hub, clock }
    }

    fn set_clock(&self, now: u64) {
        self.clock.store(now, Ordering::Relaxed);
    }

    async fn store<T: Send + 'static>(
        &self,
        task: impl FnOnce(&mut Store, u64) -> Result<T> + Send + 'static,
    ) -> T {
        self.hub.with_store(task).await.unwrap()
    }

    async fn publish(&self, records: &[&Record]) -> Vec<&'static str> {
        let wires: Vec<_> = records
            .iter()
            .map(|record| record.wire().to_vec())
            .collect();
        self.store(move |store, now| {
            let wires: Vec<_> = wires.iter().map(Vec::as_slice).collect();
            store.publish(&wires, now)
        })
        .await
        .into_iter()
        .map(|result| result.map_or_else(|code| code.as_str(), |outcome| outcome.as_str()))
        .collect()
    }

    async fn introduce(&self, server: &Server) {
        let results = self
            .publish(&[&server.inception(), &server.delegation()])
            .await;
        assert_eq!(results, ["accepted", "accepted"]);
    }

    async fn pull(&self, from: &TestHub) {
        self.try_pull(from).await.unwrap();
    }

    async fn try_pull(&self, from: &TestHub) -> Result<()> {
        pull(&self.hub, from.name, &Local(from.clone())).await
    }

    async fn announcements(&self, server: &Server) -> Vec<Vec<u8>> {
        let id = server.id();
        let page = self.store(move |store, now| store.records(KIND, id, None, now));
        page.await.wires
    }

    async fn count(&self, server: &Server) -> usize {
        let id = server.id();
        let mut count = 0;
        let mut after = None;
        loop {
            let page = self
                .store(move |store, now| store.records(KIND, id, after.as_deref(), now))
                .await;
            count += page.wires.len();
            after = page.next;
            if after.is_none() {
                return count;
            }
        }
    }

    async fn set_scope(&self, games: &[&str]) {
        let scope = Scope::new(games.iter().map(|game| game.to_string()));
        self.store(|store, _| store.set_scope(scope)).await;
    }

    async fn state(&self) -> State {
        self.store(|store, now| Ok(store.state(now))).await
    }

    async fn log_id(&self) -> [u8; 16] {
        self.store(|store, now| {
            Ok(store
                .log_page(None, &Scope::default(), now)?
                .position
                .log_id)
        })
        .await
    }

    async fn pair(&self, server: &Server) -> Option<[Vec<u8>; 2]> {
        let id = server.id();
        self.store(move |store, _| store.equivocation(KIND, id, b""))
            .await
    }
}

/// Reads another Hub of the same test directly, without HTTP.
struct Local(TestHub);

impl Peer for Local {
    async fn scope(&self) -> Result<Scope> {
        let task = |store: &mut Store, _| Ok(store.scope().clone());
        self.0.hub.with_store(task).await
    }

    async fn log(&self, since: Option<Position>) -> Result<LogPage> {
        let task = move |store: &mut Store, now| store.log_page(since, &Scope::default(), now);
        self.0.hub.with_store(task).await
    }

    async fn heads(&self, after: Option<(u8, u64)>) -> Result<HeadsPage> {
        let task = move |store: &mut Store, now| store.heads_page(after, &Scope::default(), now);
        self.0.hub.with_store(task).await
    }

    async fn fetch(&self, hashes: Vec<RecordHash>) -> Result<Vec<Vec<Vec<u8>>>> {
        let task = move |store: &mut Store, now| store.fetch(&hashes, now);
        self.0.hub.with_store(task).await
    }
}

/// Three records of one moment, lowest hash first.
fn announce(server: &Server, ts: u64, game: &str) -> Record {
    let mut draft = server.draft(ts, "");
    draft.tag = game.into();
    draft.sign(&server.key).unwrap()
}

fn triplet(server: &Server, ts: u64) -> Vec<Record> {
    let mut records: Vec<_> = ["a", "b", "c"].map(|name| server.announce(ts, name)).into();
    records.sort_by_key(Record::hash);
    records
}

fn wires(records: &[&Record]) -> Vec<Vec<u8>> {
    records
        .iter()
        .map(|record| record.wire().to_vec())
        .collect()
}

#[tokio::test]
async fn a_record_travels_through_a_chain_of_hubs() {
    let [a, b, c] = ["a", "b", "c"].map(TestHub::new);
    let server = Server::new(1);
    let first = server.announce(NOW - 1000, "first");
    a.introduce(&server).await;
    a.publish(&[&first]).await;
    b.pull(&a).await;
    c.pull(&b).await;
    assert_eq!(c.announcements(&server).await, wires(&[&first]));

    // From now on only the change log is read.
    let second = server.announce(NOW, "second");
    a.publish(&[&second]).await;
    b.pull(&a).await;
    c.pull(&b).await;
    assert_eq!(c.announcements(&server).await, wires(&[&second]));
}

#[tokio::test]
async fn more_records_than_fit_in_a_page_arrive() {
    let [a, b, c] = ["a", "b", "c"].map(TestHub::new);
    let server = Server::new(1);
    a.introduce(&server).await;
    b.pull(&a).await;
    let mut records = Vec::new();
    for tag in 0..=255_u8 {
        let mut draft = server.draft(NOW, &"x".repeat(1200));
        draft.tag = vec![tag];
        records.push(draft.sign(&server.key).unwrap());
    }
    for batch in records.chunks(64) {
        a.publish(&batch.iter().collect::<Vec<_>>()).await;
    }
    b.pull(&a).await; // through the log
    c.pull(&a).await; // through the list of headers
    for hub in [&b, &c] {
        assert_eq!(hub.count(&server).await, 256, "{}", hub.name);
    }
}

#[tokio::test]
async fn a_new_working_key_and_a_deletion_travel() {
    let [a, b] = ["a", "b"].map(TestHub::new);
    let mut server = Server::new(1);
    a.introduce(&server).await;
    a.publish(&[&server.announce(NOW, "one")]).await;
    b.pull(&a).await;
    server.rotate(9);
    let mut deletion = server.draft(NOW, "");
    deletion.deleted = true;
    deletion.body = Value::Map(Vec::new());
    let deletion = deletion.sign(&server.key).unwrap();
    let results = a.publish(&[&server.delegation(), &deletion]).await;
    assert_eq!(results, ["accepted", "accepted"]);
    b.pull(&a).await;
    assert_eq!(b.announcements(&server).await, wires(&[&deletion]));
}

#[tokio::test]
async fn a_dispute_travels() {
    let [a, b] = ["a", "b"].map(TestHub::new);
    let server = Server::new(1);
    let record = server.announce(NOW, "one");
    let rival = server.delegation_with(&["announce", "token"], 90);
    a.introduce(&server).await;
    b.introduce(&server).await;
    b.publish(&[&record]).await;
    b.pull(&a).await;
    assert_eq!(a.publish(&[&rival]).await, ["disputed"]);
    b.pull(&a).await;
    assert_eq!(b.publish(&[&record]).await, ["disputed"]);
    assert!(b.announcements(&server).await.is_empty());
}

/// Early for the receiver, although every clock is
/// within the tolerance of true time.
#[tokio::test]
async fn an_early_record_is_requested_again() {
    let [a, b] = ["a", "b"].map(TestHub::new);
    let server = Server::new(1);
    a.introduce(&server).await;
    b.pull(&a).await;
    let early = server.announce(NOW + 5 * MINUTE, "early");
    assert_eq!(a.publish(&[&early]).await, ["accepted"]);
    b.set_clock(NOW - 2 * MINUTE);
    // Time never goes back, so b needs a store that has not seen NOW.
    let b = {
        let fresh = TestHub::new("b2");
        fresh.set_clock(NOW - 2 * MINUTE);
        fresh
    };
    b.pull(&a).await;
    assert!(b.announcements(&server).await.is_empty());
    b.set_clock(NOW + MINUTE);
    b.pull(&a).await;
    assert_eq!(b.announcements(&server).await, wires(&[&early]));
}

#[tokio::test]
async fn the_cursor_waits_while_the_neighbour_is_far_ahead() {
    let [a, b] = ["a", "b"].map(TestHub::new);
    let server = Server::new(1);
    a.introduce(&server).await;
    b.pull(&a).await;
    a.set_clock(NOW + 20 * MINUTE);
    let record = server.announce(NOW + 20 * MINUTE, "ahead");
    assert_eq!(a.publish(&[&record]).await, ["accepted"]);
    b.pull(&a).await;
    assert!(b.announcements(&server).await.is_empty());
    b.set_clock(NOW + 20 * MINUTE);
    b.pull(&a).await;
    assert_eq!(b.announcements(&server).await, wires(&[&record]));
}

/// Losing track of early records would lose them for good, so a Hub that cannot
/// remember more of them reads the log again instead.
#[tokio::test]
async fn more_early_records_than_a_hub_remembers_arrive() {
    let [a, b, c] = ["a", "b", "c"].map(TestHub::new);
    // One identity cannot have that many records.
    let servers = [1, 2].map(Server::new);
    for server in &servers {
        a.introduce(server).await;
    }
    b.pull(&a).await;
    a.set_clock(NOW + 4 * MINUTE);
    let early: Vec<_> = (0..1100_u16)
        .map(|tag| {
            let server = &servers[usize::from(tag % 2)];
            let mut draft = server.draft(NOW + 9 * MINUTE, "early");
            draft.tag = tag.to_be_bytes().into();
            draft.sign(&server.key).unwrap()
        })
        .collect();
    a.publish(&early.iter().collect::<Vec<_>>()).await;
    for hub in [&b, &c] {
        hub.pull(&a).await; // b through the log, c through the list of headers
        for server in &servers {
            assert_eq!(hub.count(server).await, 0);
        }
        hub.set_clock(NOW + 4 * MINUTE);
        hub.pull(&a).await;
        for server in &servers {
            assert_eq!(hub.count(server).await, 550, "{}", hub.name);
        }
    }
}

/// Servers republish often, so evidence is usually older than the
/// current version by the time a neighbour hears of it.
#[tokio::test]
async fn evidence_travels_past_a_newer_version() {
    let [a, b] = ["a", "b"].map(TestHub::new);
    let server = Server::new(1);
    let conflict = triplet(&server, NOW - 1000);
    let newer = server.announce(NOW, "newer");
    a.introduce(&server).await;
    b.introduce(&server).await;
    b.pull(&a).await;
    a.publish(&[&conflict[1], &conflict[0]]).await;
    b.publish(&[&newer]).await;
    b.pull(&a).await;
    let expected = [conflict[0].wire().to_vec(), conflict[1].wire().to_vec()];
    assert_eq!(b.pair(&server).await, Some(expected));
    assert_eq!(b.announcements(&server).await, wires(&[&newer]));
}

#[tokio::test]
async fn hubs_agree_on_one_pair_even_after_a_newer_version() {
    let [a, b] = ["a", "b"].map(TestHub::new);
    let server = Server::new(1);
    let conflict = triplet(&server, NOW - 1000);
    let newer = server.announce(NOW, "newer");
    for hub in [&a, &b] {
        hub.introduce(&server).await;
    }
    a.publish(&[&conflict[0], &conflict[2], &newer]).await;
    b.publish(&[&conflict[0], &conflict[1], &newer]).await;
    a.pull(&b).await;
    let expected = [conflict[0].wire().to_vec(), conflict[1].wire().to_vec()];
    assert_eq!(a.pair(&server).await, Some(expected));
}

#[tokio::test]
async fn evidence_for_an_older_moment_does_not_hide_the_current_record() {
    let [a, b, c] = ["a", "b", "c"].map(TestHub::new);
    let server = Server::new(1);
    let conflict = triplet(&server, NOW - 1000);
    let newer = server.announce(NOW, "newer");
    for hub in [&a, &b] {
        hub.introduce(&server).await;
    }
    c.pull(&b).await;
    a.publish(&[&conflict[1], &conflict[0]]).await;
    b.publish(&[&newer]).await;
    b.pull(&a).await;
    c.pull(&b).await;
    assert_eq!(c.announcements(&server).await, wires(&[&newer]));
}

/// Every Hub ends up with the same pair.
#[tokio::test]
async fn hubs_agree_on_one_pair_of_three_records() {
    let [a, b] = ["a", "b"].map(TestHub::new);
    let server = Server::new(1);
    let conflict = triplet(&server, NOW);
    for hub in [&a, &b] {
        hub.introduce(&server).await;
    }
    a.publish(&[&conflict[1], &conflict[2]]).await;
    b.publish(&[&conflict[2], &conflict[0]]).await;
    a.pull(&b).await;
    b.pull(&a).await;
    let expected = [conflict[0].wire().to_vec(), conflict[1].wire().to_vec()];
    for hub in [&a, &b] {
        assert_eq!(
            hub.pair(&server).await.as_ref(),
            Some(&expected),
            "{}",
            hub.name
        );
        assert_eq!(hub.announcements(&server).await, wires(&[&conflict[0]]));
    }
}

/// Experiment E6 of the roadmap.
#[tokio::test]
async fn a_hub_restored_from_an_old_copy_catches_up_in_both_directions() {
    let dir = tempfile::tempdir().unwrap();
    let (live, copy) = (dir.path().join("b.db"), dir.path().join("copy.db"));
    let server = Server::new(1);
    let a = TestHub::new("a");
    a.introduce(&server).await;

    let b = TestHub::open("b", &live);
    b.pull(&a).await;
    b.hub.close().await.unwrap();
    drop(b);
    std::fs::copy(&live, &copy).unwrap();

    let b = TestHub::open("b", &live);
    assert_eq!(b.state().await, State::Ok);
    let first = server.announce(NOW - 1000, "first");
    a.publish(&[&first]).await;
    b.pull(&a).await;
    a.pull(&b).await;
    let old_log_id = b.log_id().await;
    b.hub.close().await.unwrap();
    drop(b);

    std::fs::copy(&copy, &live).unwrap();
    let b = TestHub::open("b", &live);
    assert_eq!(b.state().await, State::Recovering);
    assert_ne!(b.log_id().await, old_log_id);
    b.pull(&a).await;
    assert_eq!(b.state().await, State::Ok);
    assert_eq!(b.announcements(&server).await, wires(&[&first]));

    let second = server.announce(NOW, "second");
    b.publish(&[&second]).await;
    a.pull(&b).await;
    assert_eq!(a.announcements(&server).await, wires(&[&second]));
}

#[tokio::test]
async fn recovery_does_not_end_with_a_neighbour_that_is_far_ahead() {
    let [a, b] = ["a", "b"].map(TestHub::new);
    b.store(|store, _| store.begin_recovery()).await;
    a.set_clock(NOW + 20 * MINUTE);
    b.pull(&a).await;
    assert_eq!(b.state().await, State::Recovering);
    b.set_clock(NOW + 20 * MINUTE);
    b.pull(&a).await;
    assert_eq!(b.state().await, State::Ok);
}

#[tokio::test]
async fn an_unclean_stop_starts_a_new_log() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hub.db");
    let hub = TestHub::open("a", &path);
    let id = hub.log_id().await;
    hub.hub.close().await.unwrap();
    drop(hub);
    let hub = TestHub::open("a", &path);
    assert_eq!(hub.log_id().await, id);
    drop(hub); // Without closing, as after a power failure.
    let hub = TestHub::open("a", &path);
    assert_ne!(hub.log_id().await, id);
    assert_eq!(hub.state().await, State::Recovering);
}

#[tokio::test]
async fn a_lost_database_is_noticed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hub.db");
    let hub = TestHub::open("a", &path);
    hub.hub.close().await.unwrap();
    drop(hub);
    std::fs::remove_file(&path).unwrap();
    let hub = TestHub::open("a", &path);
    hub.set_clock(NOW - DAY);
    assert_eq!(
        hub.state().await,
        State::ClockSuspect,
        "time is kept apart from the database"
    );
    hub.set_clock(NOW);
    assert_eq!(hub.state().await, State::Recovering);
}

#[tokio::test]
async fn a_cursor_older_than_the_log_leads_to_a_full_comparison() {
    let [a, b] = ["a", "b"].map(TestHub::new);
    let server = Server::new(1);
    a.introduce(&server).await;
    b.pull(&a).await;
    let mut profile = server.draft(NOW, "profile");
    profile.kind = "server.profile".into();
    profile.expires = NOW + 20 * DAY;
    let profile = profile.sign(&server.key).unwrap();
    a.publish(&[&profile]).await;
    for hub in [&a, &b] {
        hub.set_clock(NOW + 2 * DAY);
        hub.store(|store, now| store.purge(now)).await;
    }
    b.pull(&a).await;
    let id = server.id();
    let page = b
        .store(move |store, now| store.records("server.profile", id, None, now))
        .await;
    assert_eq!(page.wires, wires(&[&profile]));
}

/// A neighbour that never stops cannot keep a Hub busy.
#[tokio::test]
async fn a_log_that_does_not_advance_is_refused() {
    struct Endless;
    impl Peer for Endless {
        async fn scope(&self) -> Result<Scope> {
            Ok(Scope::default())
        }
        async fn log(&self, since: Option<Position>) -> Result<LogPage> {
            Ok(LogPage {
                now: NOW,
                position: since.unwrap_or(Position {
                    log_id: [1; 16],
                    pos: 5,
                }),
                reset: since.is_none(),
                more: true,
                headers: Vec::new(),
            })
        }
        async fn heads(&self, _: Option<(u8, u64)>) -> Result<HeadsPage> {
            Ok(HeadsPage {
                now: NOW,
                headers: Vec::new(),
                next: None,
            })
        }
        async fn fetch(&self, _: Vec<RecordHash>) -> Result<Vec<Vec<Vec<u8>>>> {
            Ok(Vec::new())
        }
    }
    let hub = TestHub::new("a");
    assert!(pull(&hub.hub, "endless", &Endless).await.is_err());
}

/// A small generator, so that a failure can be repeated from its seed.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % limit
    }
}

/// Random histories of three Hubs in a line, with clocks that differ, lost
/// databases, rotated keys and records signed twice. Afterwards the Hubs
/// synchronize undisturbed and must agree on everything.
#[tokio::test]
async fn hubs_converge_after_random_histories() {
    for seed in 0..200 {
        let mut random = Random(seed);
        let mut hubs = ["a", "b", "c"].map(TestHub::new);
        let offsets = [0; 3].map(|_| random.below(5) * MINUTE);
        let mut servers = [Server::new(1), Server::new(2)];
        let mut now = NOW;
        let mut sent: Vec<Record> = servers.iter().map(Server::inception).collect();
        for _ in 0..40 {
            now += random.below(3) * MINUTE;
            for (hub, offset) in hubs.iter().zip(offsets) {
                hub.set_clock(now + offset);
            }
            let server = &mut servers[random.below(2) as usize];
            let mut news = Vec::new();
            match random.below(10) {
                0 => {
                    server.key = ed25519_dalek::SigningKey::from_bytes(&[seed as u8; 32]);
                    server.generation = now / 1000;
                    news.push(server.delegation());
                }
                1 => news.push(server.delegation_with(&["announce", "token"], 90)),
                2 => {
                    // This Hub loses everything it knows.
                    let lost = random.below(3) as usize;
                    let fresh = TestHub::new(hubs[lost].name);
                    fresh.set_clock(now + offsets[lost]);
                    fresh.store(|store, _| store.begin_recovery()).await;
                    hubs[lost] = fresh;
                }
                3 => {
                    let ts = now + random.below(6) * MINUTE;
                    news.extend(
                        triplet(server, ts)
                            .into_iter()
                            .skip(random.below(2) as usize),
                    );
                }
                4 => news.push(server.delegation()),
                _ => {
                    let ts = now + random.below(6) * MINUTE;
                    news.push(server.announce(ts, &now.to_string()));
                }
            }
            for record in &news {
                hubs[random.below(3) as usize].publish(&[record]).await;
            }
            sent.extend(news);
            let old = &sent[random.below(sent.len() as u64) as usize];
            hubs[random.below(3) as usize].publish(&[old]).await;
            let (from, to) = [(0, 1), (1, 0), (1, 2), (2, 1)][random.below(4) as usize];
            hubs[to].pull(&hubs[from]).await;
        }
        // Late enough for no record to be early anywhere.
        now += 6 * MINUTE;
        for (hub, offset) in hubs.iter().zip(offsets) {
            hub.set_clock(now + offset);
        }
        for _ in 0..3 {
            for (from, to) in [(0, 1), (1, 2), (2, 1), (1, 0)] {
                hubs[to].pull(&hubs[from]).await;
            }
        }
        // Then one moment that is the same for all.
        for hub in &hubs {
            hub.set_clock(now + 5 * MINUTE);
        }
        let mut contents = Vec::new();
        for hub in &hubs {
            let heads = hub
                .store(|store, now| store.heads_page(None, &Scope::default(), now))
                .await;
            assert!(heads.next.is_none());
            let mut headers = heads.headers;
            headers.sort_by_key(|header| (header.hash, header.evidence));
            contents.push(headers);
        }
        assert!(contents[0] == contents[1], "seed {seed}: a and b differ");
        assert!(contents[1] == contents[2], "seed {seed}: b and c differ");
    }
}

#[tokio::test]
async fn a_hub_for_one_game_passes_on_replaced_keys_of_all() {
    let [all, chess, last] = ["all", "chess", "last"].map(TestHub::new);
    chess.set_scope(&["chess"]).await;
    let mut server = Server::new(1);
    all.introduce(&server).await;
    let (inside, outside) = (
        announce(&server, NOW, "chess"),
        announce(&server, NOW, "go"),
    );
    all.publish(&[&inside, &outside]).await;
    chess.pull(&all).await;
    assert_eq!(chess.announcements(&server).await, wires(&[&inside]));
    assert_eq!(chess.publish(&[&outside]).await, ["policy"]);

    server.rotate(2);
    all.publish(&[&server.delegation()]).await;
    chess.pull(&all).await;
    last.pull(&chess).await;
    let id = server.id();
    let identity = last.store(move |store, _| store.identity(id)).await;
    assert_eq!(
        identity.unwrap().delegations,
        wires(&[&server.delegation()])
    );
}

#[tokio::test]
async fn a_game_that_returns_to_the_scope_is_complete_again() {
    let (a, b) = (TestHub::new("a"), TestHub::new("b"));
    let server = Server::new(1);
    a.introduce(&server).await;
    let record = announce(&server, NOW, "go");
    a.publish(&[&record]).await;
    b.pull(&a).await;
    b.set_scope(&["chess"]).await;
    assert_eq!(b.count(&server).await, 0);
    b.pull(&a).await;
    b.set_scope(&["chess", "go"]).await;
    b.pull(&a).await;
    assert_eq!(b.announcements(&server).await, wires(&[&record]));

    // The neighbours of b find the returned record in its log.
    let c = TestHub::new("c");
    c.pull(&b).await;
    assert_eq!(c.count(&server).await, 1);
}

/// A Hub with only some of the games cannot tell what else was lost.
#[tokio::test]
async fn recovery_ends_when_the_neighbours_have_all_games_together() {
    let [chess, go, all, lost] = ["chess", "go", "all", "lost"].map(TestHub::new);
    let server = Server::new(1);
    let records = ["chess", "go"].map(|game| announce(&server, NOW, game));
    chess.set_scope(&["chess"]).await;
    go.set_scope(&["go", "poker"]).await;
    for hub in [&chess, &go, &all] {
        hub.introduce(&server).await;
        hub.publish(&records.each_ref()).await;
    }

    lost.set_scope(&["chess", "go"]).await;
    lost.store(|store, _| store.begin_recovery()).await;
    lost.pull(&chess).await;
    lost.pull(&chess).await;
    assert_eq!(lost.state().await, State::Recovering);
    assert_eq!(lost.count(&server).await, 1);
    lost.pull(&go).await;
    assert_eq!(lost.state().await, State::Ok);
    assert_eq!(lost.count(&server).await, 2);

    lost.set_scope(&[]).await;
    lost.store(|store, _| store.begin_recovery()).await;
    lost.pull(&chess).await;
    lost.pull(&go).await;
    assert_eq!(lost.state().await, State::Recovering);
    lost.pull(&all).await;
    assert_eq!(lost.state().await, State::Ok);
}

/// Every pair of Hubs has to agree on the games that both of them store.
#[tokio::test]
async fn hubs_with_different_scopes_converge() {
    const GAMES: [&str; 3] = ["chess", "go", "poker"];
    for seed in 0..200 {
        let mut random = Random(seed);
        let hubs = ["a", "b", "c"].map(TestHub::new);
        let mut scopes: [Vec<&str>; 3] = Default::default();
        let mut servers = [Server::new(1), Server::new(2)];
        let mut now = NOW;
        let mut sent: Vec<Record> = servers.iter().map(Server::inception).collect();
        for _ in 0..40 {
            now += random.below(3) * MINUTE;
            for hub in &hubs {
                hub.set_clock(now);
            }
            let server = &mut servers[random.below(2) as usize];
            let game = GAMES[random.below(3) as usize];
            match random.below(10) {
                0 => {
                    server.key = ed25519_dalek::SigningKey::from_bytes(&[seed as u8; 32]);
                    server.generation = now / 1000;
                    sent.push(server.delegation());
                }
                1 | 2 => {
                    let changed = random.below(3) as usize;
                    let mask = random.below(8);
                    let games = GAMES.iter().zip(0..);
                    let games = games.filter(|(_, bit)| mask & (1 << bit) != 0);
                    scopes[changed] = games.map(|(game, _)| *game).collect();
                    hubs[changed].set_scope(&scopes[changed]).await;
                }
                3 => sent.push(server.delegation()),
                4 => {
                    for name in ["x", "y"] {
                        let mut draft = server.draft(now, name);
                        draft.tag = game.into();
                        sent.push(draft.sign(&server.key).unwrap());
                    }
                }
                _ => sent.push(announce(server, now, game)),
            }
            for record in [
                sent.last().unwrap(),
                &sent[random.below(sent.len() as u64) as usize],
            ] {
                hubs[random.below(3) as usize].publish(&[record]).await;
            }
            let to = random.below(3) as usize;
            let from = (to + 1 + random.below(2) as usize) % 3;
            hubs[to].pull(&hubs[from]).await;
        }
        for _ in 0..3 {
            for (from, to) in [(0, 1), (1, 2), (2, 0), (1, 0), (2, 1), (0, 2)] {
                hubs[to].pull(&hubs[from]).await;
            }
        }
        for (a, b) in [(0, 1), (1, 2), (0, 2)] {
            let mut contents = Vec::new();
            for hub in [a, b] {
                let heads =
                    hubs[hub].store(|store, now| store.heads_page(None, &Scope::default(), now));
                let mut headers = heads.await.headers;
                headers.retain(|header| {
                    header.is_identity()
                        || [a, b].iter().all(|hub| {
                            let is_inside = |game: &&str| game.as_bytes() == header.tag;
                            scopes[*hub].is_empty() || scopes[*hub].iter().any(is_inside)
                        })
                });
                headers.sort_by_key(|header| (header.hash, header.evidence));
                contents.push(headers);
            }
            assert!(
                contents[0] == contents[1],
                "seed {seed}: {a} and {b} differ"
            );
        }
    }
}
