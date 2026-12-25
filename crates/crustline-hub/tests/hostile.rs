//! What neighbours and authors with bad intentions can do to a Hub.

mod common;

use std::sync::Arc;

use anyhow::Result;
use common::{DAY, NET, NOW, Server};
use crustline_core::Code;
use crustline_core::record::{Record, RecordHash, Signer};
use crustline_hub::http::Hub;
use crustline_hub::store::{HeadsPage, LogPage, MAX_RECORDS, Outcome, Position, Scope, Store};
use crustline_hub::sync::{Peer, pull};

fn new_hub() -> Arc<Hub> {
    Arc::new(Hub::new(Store::in_memory(NET).unwrap(), || NOW))
}

async fn publish(hub: &Arc<Hub>, records: Vec<Record>) -> Vec<&'static str> {
    let task = move |store: &mut Store, now| {
        let wires: Vec<_> = records.iter().map(Record::wire).collect();
        store.publish(&wires, now)
    };
    let results = hub.with_store(task).await.unwrap();
    results
        .into_iter()
        .map(|result| result.map_or_else(Code::as_str, Outcome::as_str))
        .collect()
}

const ACCEPTED: &str = "accepted";

/// A record that stays valid for a long time.
fn lasting(author: &Server, slot: &str, number: usize, size: usize) -> Record {
    let mut draft = author.draft(NOW, &"x".repeat(size));
    draft.kind = "unknown".into();
    draft.tag = number.to_string().into();
    draft.expires = NOW + 300 * DAY;
    draft.signer = Signer::Slot {
        slot: slot.into(),
        generation: author.generation,
    };
    draft.sign(&author.key).unwrap()
}

/// Reads another Hub of the same test directly, without HTTP.
struct Honest(Arc<Hub>);

impl Peer for Honest {
    async fn scope(&self) -> Result<Scope> {
        Ok(Scope::default())
    }

    async fn log(&self, since: Option<Position>) -> Result<LogPage> {
        let task = move |store: &mut Store, now| store.log_page(since, &Scope::default(), now);
        self.0.with_store(task).await
    }

    async fn heads(&self, after: Option<(u8, u64)>) -> Result<HeadsPage> {
        let task = move |store: &mut Store, now| store.heads_page(after, &Scope::default(), now);
        self.0.with_store(task).await
    }

    async fn fetch(&self, hashes: Vec<RecordHash>) -> Result<Vec<Vec<Vec<u8>>>> {
        let task = move |store: &mut Store, now| store.fetch(&hashes, now);
        self.0.with_store(task).await
    }
}

/// An identity can have more slots than a Hub keeps. Its author can then give
/// each Hub others, so that one refuses for good what its neighbour offers.
#[tokio::test]
async fn an_author_cannot_hold_up_the_synchronization_of_two_hubs() {
    let (near, far) = (new_hub(), new_hub());
    let author = Server::new(1);
    let delegations = |from: usize| {
        let slots = (from..from + 16).map(|slot| author.delegation_of(&format!("slot-{slot}")));
        std::iter::once(author.inception()).chain(slots).collect()
    };
    publish(&near, delegations(0)).await;
    publish(&far, delegations(16)).await;
    let records: Vec<_> = (0..1001)
        .map(|number| lasting(&author, "slot-16", number, 0))
        .collect();
    let results = publish(&far, records).await;
    assert_eq!(results[..MAX_RECORDS], [ACCEPTED; MAX_RECORDS]);

    pull(&near, "far", &Honest(far)).await.unwrap();
    let progress = near.with_store(|store, _| Ok((store.cursor("far")?, store.deferred("far")?)));
    let (cursor, deferred) = progress.await.unwrap();
    assert!(
        cursor.is_some(),
        "every synchronization starts from the beginning"
    );
    assert_eq!(deferred, []);
}

#[tokio::test]
async fn one_identity_cannot_have_any_number_of_records() {
    let hub = new_hub();
    let author = Server::new(1);
    publish(&hub, vec![author.inception(), author.delegation()]).await;
    let records = |numbers: std::ops::Range<usize>| {
        numbers
            .map(|number| lasting(&author, "node", number, 0))
            .collect()
    };
    let results = publish(&hub, records(0..MAX_RECORDS)).await;
    assert_eq!(results, [ACCEPTED; MAX_RECORDS]);
    let results = publish(&hub, records(MAX_RECORDS..MAX_RECORDS + 1)).await;
    assert_eq!(results, ["policy"]);
    // What is there can still be replaced.
    let mut draft = author.draft(NOW + 1, "");
    draft.kind = "unknown".into();
    draft.tag = "0".into();
    let newer = draft.sign(&author.key).unwrap();
    assert_eq!(publish(&hub, vec![newer]).await, [ACCEPTED]);
}

/// Servers that were here before a flood of new identities stay listed, and
/// new ones find a place afterwards.
#[test]
fn a_flood_does_not_fill_the_disk_or_push_out_known_servers() {
    const SIZE: u64 = 4 << 20;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hub.db");
    let mut store = Store::open(&path, NET).unwrap().max_size(SIZE);
    let mut publish = |records: &[Record], now| {
        let wires: Vec<_> = records.iter().map(Record::wire).collect();
        let results = store.publish(&wires, now).unwrap();
        assert!(
            results
                .iter()
                .all(|result| *result == Ok(Outcome::Accepted))
        );
        store.identity(records[0].subject_id()).unwrap().is_some()
    };
    let with_record = |seed, size| {
        let server = Server::new(seed);
        let record = lasting(&server, "node", 0, size);
        [server.inception(), server.delegation(), record]
    };
    let known = with_record(0, 10);
    publish(&known, NOW);
    for seed in 1..=200 {
        let author = Server::new(seed);
        let records = (0..10).map(|number| lasting(&author, "node", number, 7000));
        let mut flood = vec![author.inception(), author.delegation()];
        flood.extend(records);
        publish(&flood, NOW + 1);
    }
    let id = known[0].subject_id();
    let is_new_kept = publish(&with_record(201, 10), NOW + 2);
    assert!(is_new_kept);
    assert!(store.identity(id).unwrap().is_some());
    assert_eq!(
        store.records("unknown", id, None, NOW).unwrap().wires.len(),
        1
    );
    drop(store);
    let size = std::fs::metadata(path).unwrap().len();
    assert!(size < SIZE + SIZE / 2, "{size}");
}
