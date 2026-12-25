mod common;

use common::{DAY, GEN, MINUTE, NET, NOW, Server};
use crustline_core::Code;
use crustline_core::cbor::Value;
use crustline_core::record::Record;
use crustline_hub::store::{Outcome, Store};

const KIND: &str = "server.announce";

fn store() -> Store {
    Store::in_memory(NET).unwrap()
}

fn publish(store: &mut Store, record: &Record, now: u64) -> Result<Outcome, Code> {
    store.publish(&[record.wire()], now).unwrap().remove(0)
}

/// A store that knows the server's identity.
fn store_with(server: &Server) -> Store {
    let mut store = store();
    introduce(&mut store, server);
    store
}

fn introduce(store: &mut Store, server: &Server) {
    for record in [server.inception(), server.delegation()] {
        publish(store, &record, NOW).unwrap();
    }
}

fn announcements(store: &Store, server: &Server, now: u64) -> Vec<Vec<u8>> {
    let page = store.records(KIND, server.id(), None, now).unwrap();
    assert!(page.next.is_none());
    page.wires
}

#[test]
fn stores_the_original_bytes() {
    let server = Server::new(1);
    let mut store = store_with(&server);
    let record = server.announce(NOW, "one");
    assert_eq!(publish(&mut store, &record, NOW), Ok(Outcome::Accepted));
    assert_eq!(announcements(&store, &server, NOW), [record.wire()]);
}

#[test]
fn keeps_records_after_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hub.db");
    let server = Server::new(1);
    let record = server.announce(NOW, "one");
    let mut store = Store::open(&path, NET).unwrap();
    introduce(&mut store, &server);
    publish(&mut store, &record, NOW).unwrap();
    drop(store);

    let mut store = Store::open(&path, NET).unwrap();
    assert_eq!(announcements(&store, &server, NOW), [record.wire()]);
    assert_eq!(publish(&mut store, &record, NOW), Ok(Outcome::Duplicate));
}

#[test]
fn refuses_a_database_of_another_network() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hub.db");
    drop(Store::open(&path, NET).unwrap());
    let other = crustline_core::record::Network(*b"otherone");
    assert!(Store::open(&path, other).is_err());
}

#[test]
fn reports_each_record_of_a_batch_separately() {
    let server = Server::new(1);
    let stranger = Server::new(2);
    let (inception, delegation) = (server.inception(), server.delegation());
    let (record, unknown) = (server.announce(NOW, "one"), stranger.announce(NOW, "two"));
    let batch: [&[u8]; 6] = [
        inception.wire(),
        delegation.wire(),
        b"\xff",
        record.wire(),
        unknown.wire(),
        record.wire(),
    ];
    assert_eq!(
        store().publish(&batch, NOW).unwrap(),
        [
            Ok(Outcome::Accepted),
            Ok(Outcome::Accepted),
            Err(Code::BadFormat),
            Ok(Outcome::Accepted),
            Err(Code::BadChain),
            Ok(Outcome::Duplicate),
        ]
    );
}

#[test]
fn a_later_version_replaces_an_earlier_one_in_any_order() {
    let server = Server::new(1);
    let (old, new) = (server.announce(NOW - 5, "old"), server.announce(NOW, "new"));

    let mut store = store_with(&server);
    publish(&mut store, &old, NOW).unwrap();
    assert_eq!(publish(&mut store, &new, NOW), Ok(Outcome::Accepted));
    assert_eq!(announcements(&store, &server, NOW), [new.wire()]);

    let mut store = store_with(&server);
    publish(&mut store, &new, NOW).unwrap();
    assert_eq!(publish(&mut store, &old, NOW), Err(Code::Stale));
    assert_eq!(announcements(&store, &server, NOW), [new.wire()]);
}

#[test]
fn records_with_different_tags_are_independent() {
    let server = Server::new(1);
    let mut store = store_with(&server);
    let tagged: Vec<_> = [b"b", b"a"]
        .map(|tag| {
            let mut draft = server.draft(NOW, "x");
            draft.tag = tag.to_vec();
            draft.sign(&server.key).unwrap()
        })
        .into();
    for record in &tagged {
        assert_eq!(publish(&mut store, record, NOW), Ok(Outcome::Accepted));
    }
    let expected = [tagged[1].wire(), tagged[0].wire()];
    assert_eq!(announcements(&store, &server, NOW), expected);
}

#[test]
fn an_old_version_cannot_return_after_the_new_one_expired() {
    let server = Server::new(1);
    let mut store = store_with(&server);
    let mut long = server.draft(NOW - MINUTE, "long");
    long.expires = NOW + 14 * MINUTE;
    let long = long.sign(&server.key).unwrap();
    let mut short = server.draft(NOW, "short");
    short.expires = NOW + 1;
    let short = short.sign(&server.key).unwrap();

    publish(&mut store, &short, NOW).unwrap();
    let later = NOW + MINUTE;
    store.purge(later).unwrap();
    assert!(announcements(&store, &server, later).is_empty());
    assert_eq!(publish(&mut store, &long, later), Err(Code::Stale));
}

#[test]
fn two_records_of_one_moment_converge_and_leave_evidence() {
    let server = Server::new(1);
    let mut versions: Vec<_> = ["a", "b", "c"]
        .map(|name| server.announce(NOW, name))
        .into();
    versions.sort_by_key(Record::hash);
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for order in orders {
        let mut store = store_with(&server);
        assert!(!store.is_equivocated(server.id()).unwrap());
        for (position, index) in order.into_iter().enumerate() {
            let expected = match position {
                0 => Outcome::Accepted,
                _ => Outcome::Equivocated,
            };
            assert_eq!(publish(&mut store, &versions[index], NOW), Ok(expected));
        }
        assert_eq!(announcements(&store, &server, NOW), [versions[0].wire()]);
        assert!(store.is_equivocated(server.id()).unwrap());
        assert_eq!(
            store.equivocation(KIND, server.id(), b"").unwrap(),
            Some([versions[0].wire().to_vec(), versions[1].wire().to_vec()])
        );
        // The known half of the pair is not news.
        let again = publish(&mut store, &versions[1], NOW);
        assert_eq!(again, Ok(Outcome::Duplicate));
    }
}

#[test]
fn a_contradiction_cannot_be_proven_once_the_other_record_is_gone() {
    let server = Server::new(1);
    let mut versions: Vec<_> = [(1, "a"), (2, "b"), (3, "c")]
        .map(|(minutes, name)| {
            let mut draft = server.draft(NOW, name);
            draft.expires = NOW + minutes * MINUTE;
            draft.sign(&server.key).unwrap()
        })
        .into();
    // Whichever record expires first is stored, then purged.
    let gone = versions.remove(0);
    let later = NOW + MINUTE;
    for other in &versions {
        let mut store = store_with(&server);
        publish(&mut store, &gone, NOW).unwrap();
        store.purge(later).unwrap();
        let expected = if other.hash() < gone.hash() {
            Ok(Outcome::Accepted)
        } else {
            Err(Code::Stale)
        };
        assert_eq!(publish(&mut store, other, later), expected);
        assert!(!store.is_equivocated(server.id()).unwrap());
    }
}

#[test]
fn a_deletion_replaces_the_record_and_is_served() {
    let server = Server::new(1);
    let mut store = store_with(&server);
    let record = server.announce(NOW - 5, "one");
    publish(&mut store, &record, NOW).unwrap();
    let mut deletion = server.draft(NOW, "");
    deletion.deleted = true;
    deletion.body = Value::Map(Vec::new());
    let deletion = deletion.sign(&server.key).unwrap();
    assert_eq!(publish(&mut store, &deletion, NOW), Ok(Outcome::Accepted));
    assert_eq!(announcements(&store, &server, NOW), [deletion.wire()]);
    assert_eq!(publish(&mut store, &record, NOW), Err(Code::Stale));
}

#[test]
fn replacing_the_working_key_removes_its_records() {
    let mut server = Server::new(1);
    let mut store = store_with(&server);
    let old = server.announce(NOW, "old");
    publish(&mut store, &old, NOW).unwrap();

    server.rotate(9);
    let delegation = server.delegation();
    assert_eq!(publish(&mut store, &delegation, NOW), Ok(Outcome::Accepted));
    assert!(announcements(&store, &server, NOW).is_empty());
    assert_eq!(publish(&mut store, &old, NOW), Err(Code::BadChain));

    // The generation outranks the time of signing.
    let new = server.announce(NOW - 1000, "new");
    assert_eq!(publish(&mut store, &new, NOW), Ok(Outcome::Accepted));
}

#[test]
fn a_disputed_slot_removes_its_records_and_keeps_both_delegations() {
    let mut server = Server::new(1);
    let mut store = store_with(&server);
    let record = server.announce(NOW, "one");
    publish(&mut store, &record, NOW).unwrap();

    let rival = server.delegation_with(&["announce", "token"], 90);
    assert_eq!(publish(&mut store, &rival, NOW), Err(Code::Disputed));
    assert!(announcements(&store, &server, NOW).is_empty());
    assert_eq!(publish(&mut store, &record, NOW), Err(Code::Disputed));

    let identity = store.identity(server.id()).unwrap().unwrap();
    assert!(identity.disputed);
    let mut expected = [server.delegation(), rival];
    expected.sort_by_key(Record::hash);
    let expected: Vec<_> = expected
        .iter()
        .map(|record| record.wire().to_vec())
        .collect();
    assert_eq!(identity.delegations, expected);

    server.rotate(9);
    let delegation = server.delegation();
    assert_eq!(publish(&mut store, &delegation, NOW), Ok(Outcome::Accepted));
    let identity = store.identity(server.id()).unwrap().unwrap();
    assert!(!identity.disputed);
    assert_eq!(identity.delegations, [delegation.wire()]);
    assert_eq!(identity.inception, server.inception().wire());
}

#[test]
fn unknown_identity_is_none() {
    assert!(store().identity(Server::new(1).id()).unwrap().is_none());
}

#[test]
fn expired_records_are_not_served() {
    let server = Server::new(1);
    let mut store = store_with(&server);
    let record = server.announce(NOW, "one");
    publish(&mut store, &record, NOW).unwrap();
    let last = record.expires() - 1;
    assert_eq!(announcements(&store, &server, last).len(), 1);
    assert!(announcements(&store, &server, last + 1).is_empty());
}

#[test]
fn records_are_not_served_after_their_delegation_ended() {
    let server = Server::new(1);
    let mut store = store();
    publish(&mut store, &server.inception(), NOW).unwrap();
    publish(&mut store, &server.delegation_with(&["announce"], 1), NOW).unwrap();
    let mut draft = server.draft(NOW, "one");
    draft.kind = "server.profile".into();
    draft.expires = NOW + 10 * DAY;
    publish(&mut store, &draft.sign(&server.key).unwrap(), NOW).unwrap();

    let end = GEN * 1000 + DAY;
    let count = |now| {
        let page = store.records("server.profile", server.id(), None, now);
        page.unwrap().wires.len()
    };
    assert_eq!((count(end), count(end + 1)), (1, 0));
}

#[test]
fn a_replaced_delegation_cannot_return_while_it_could_be_valid() {
    let mut server = Server::new(1);
    let old = server.delegation_with(&["announce"], 400);
    let mut store = store();
    publish(&mut store, &server.inception(), NOW).unwrap();
    server.rotate(9);
    publish(&mut store, &server.delegation_with(&["announce"], 1), NOW).unwrap();

    let last_chance = (GEN + 400 * 86_400) * 1000;
    store.purge(last_chance).unwrap();
    assert_eq!(publish(&mut store, &old, last_chance), Err(Code::Stale));

    let forgotten = (server.generation + 400 * 86_400) * 1000 + 5 * MINUTE + 1;
    store.purge(forgotten).unwrap();
    assert!(store.identity(server.id()).unwrap().is_none());
}

#[test]
fn a_fresh_inception_survives_until_its_delegation_arrives() {
    let server = Server::new(1);
    let mut store = store();
    publish(&mut store, &server.inception(), NOW).unwrap();
    store.purge(NOW + MINUTE).unwrap();
    assert!(store.identity(server.id()).unwrap().is_some());
    store.purge(NOW + DAY).unwrap();
    assert!(store.identity(server.id()).unwrap().is_none());
}

#[test]
fn long_lists_are_split_into_pages() {
    let server = Server::new(1);
    let mut store = store_with(&server);
    let mut expected = Vec::new();
    for tag in 0..20_u8 {
        let mut draft = server.draft(NOW, &"x".repeat(1500));
        draft.tag = vec![tag];
        let record = draft.sign(&server.key).unwrap();
        publish(&mut store, &record, NOW).unwrap();
        expected.push(record.wire().to_vec());
    }
    let mut found = Vec::new();
    let mut after = None;
    loop {
        let page = store
            .records(KIND, server.id(), after.as_deref(), NOW)
            .unwrap();
        assert!(page.wires.iter().map(Vec::len).sum::<usize>() <= 16 * 1024);
        found.extend(page.wires);
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(found, expected);
}

#[test]
fn time_never_goes_back_even_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hub.db");
    let mut store = Store::open(&path, NET).unwrap();
    assert_eq!(store.advance_clock(NOW).unwrap(), NOW);
    assert_eq!(store.advance_clock(NOW - 1).unwrap(), NOW);
    assert_eq!(store.advance_clock(NOW + 5).unwrap(), NOW + 5);
    store.save_clock().unwrap();
    drop(store);

    let mut store = Store::open(&path, NET).unwrap();
    assert_eq!(store.advance_clock(NOW - DAY).unwrap(), NOW + 5);
}

#[test]
fn time_is_saved_at_least_every_minute() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hub.db");
    let mut store = Store::open(&path, NET).unwrap();
    store.advance_clock(NOW).unwrap();
    store.advance_clock(NOW + MINUTE).unwrap();
    store.advance_clock(NOW + MINUTE + 1).unwrap();
    drop(store); // As after a crash: nothing was saved on purpose.
    let mut store = Store::open(&path, NET).unwrap();
    assert_eq!(store.advance_clock(0).unwrap(), NOW + MINUTE);
}
