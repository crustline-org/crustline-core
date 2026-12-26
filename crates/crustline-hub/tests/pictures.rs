//! Which pictures a Hub keeps, shows and passes on.

mod common;

use std::sync::Arc;

use common::{MINUTE, NET, NOW, Server, picture};
use crustline_core::picture::{Picture, Size};
use crustline_core::profile::{self, JoinScreen};
use crustline_core::record::Draft;
use crustline_hub::client::HttpPeer;
use crustline_hub::http::{Hub, router};
use crustline_hub::store::{MAX_PICTURES, PictureDesk, Reception, Store};
use crustline_hub::sync::{pull, pull_pictures};
use tokio::net::TcpListener;

const GAME: &str = "org.example.game";

fn introduce(store: &mut Store, server: &Server, now: u64) {
    let records = [server.inception(), server.delegation()];
    let wires = records.each_ref().map(|record| record.wire());
    assert!(
        store
            .publish(&wires, now)
            .unwrap()
            .iter()
            .all(Result::is_ok)
    );
}

fn name(store: &mut Store, server: &Server, ts: u64, game: &str, picture: &Picture) {
    let record = server.announce_picture(ts, game, picture);
    assert!(store.publish(&[record.wire()], ts).unwrap()[0].is_ok());
}

/// Whether the Hub shows it.
fn has(store: &Store, picture: &Picture, now: u64) -> bool {
    let stored = store.picture(picture.hash(), now).unwrap();
    assert!(
        stored
            .as_deref()
            .is_none_or(|bytes| bytes == picture.bytes())
    );
    stored.is_some()
}

#[test]
fn only_a_picture_that_a_valid_record_names_is_kept() {
    let (server, first, second) = (Server::new(1), picture(1, 100), picture(2, 100));
    let mut store = Store::in_memory(NET).unwrap();
    introduce(&mut store, &server, NOW);
    assert!(!store.wants_picture(first.hash(), NOW).unwrap());
    assert_eq!(
        store.take_picture(&first, NOW).unwrap(),
        Reception::Unwanted
    );

    name(&mut store, &server, NOW, GAME, &first);
    assert!(store.wants_picture(first.hash(), NOW).unwrap());
    assert_eq!(store.missing_pictures(9, NOW).unwrap(), [first.hash()]);
    assert_eq!(
        store.take_picture(&first, NOW).unwrap(),
        Reception::Accepted
    );
    assert_eq!(
        store.take_picture(&first, NOW).unwrap(),
        Reception::Duplicate
    );
    assert!(has(&store, &first, NOW));
    assert!(!store.wants_picture(first.hash(), NOW).unwrap());
    store.purge(NOW).unwrap();
    assert!(has(&store, &first, NOW));

    // A new announcement names another picture.
    let now = NOW + MINUTE;
    name(&mut store, &server, now, GAME, &second);
    assert!(!has(&store, &first, now));
    assert_eq!(store.missing_pictures(9, now).unwrap(), [second.hash()]);
    store.take_picture(&second, now).unwrap();

    // The announcement ends, and the picture with it.
    let later = now + 16 * MINUTE;
    assert!(!has(&store, &second, later));
    store.purge(later).unwrap();
    name(&mut store, &server, later, GAME, &second);
    assert!(store.wants_picture(second.hash(), later).unwrap());
}

#[test]
fn a_picture_stays_while_another_server_names_it() {
    let (a, b, shared) = (Server::new(1), Server::new(2), picture(1, 100));
    let mut store = Store::in_memory(NET).unwrap();
    for server in [&a, &b] {
        introduce(&mut store, server, NOW);
        name(&mut store, server, NOW, GAME, &shared);
    }
    store.take_picture(&shared, NOW).unwrap();
    name(&mut store, &a, NOW + 1, GAME, &picture(2, 100));
    store.purge(NOW + 1).unwrap();
    assert!(has(&store, &shared, NOW + 1));
}

#[test]
fn one_server_has_only_a_few_pictures() {
    let server = Server::new(1);
    let mut store = Store::in_memory(NET).unwrap();
    introduce(&mut store, &server, NOW);
    for seed in 0..=MAX_PICTURES as u8 {
        let game = format!("org.example.game{seed}");
        name(&mut store, &server, NOW, &game, &picture(seed, 100));
    }
    assert_eq!(store.missing_pictures(99, NOW).unwrap().len(), MAX_PICTURES);
    // Renewing an announcement does not use up more.
    name(
        &mut store,
        &server,
        NOW + 1,
        "org.example.game0",
        &picture(0, 100),
    );
    assert!(
        store
            .wants_picture(picture(0, 100).hash(), NOW + 1)
            .unwrap()
    );
}

#[test]
fn a_flood_of_pictures_does_not_push_out_older_servers() {
    // Room for two.
    let mut store = Store::in_memory(NET)
        .unwrap()
        .max_pictures(2 * Size::List.max_bytes() as u64);
    let pictures: Vec<_> = (1..=4)
        .map(|n| picture(n, Size::List.max_bytes()))
        .collect();
    // In this order, each server is newer than the one before.
    for (seed, picture) in (1..).zip(&pictures) {
        let (server, now) = (Server::new(seed), NOW + u64::from(seed));
        introduce(&mut store, &server, now);
        name(&mut store, &server, now, GAME, picture);
    }
    let now = NOW + 9;
    for n in [1, 2] {
        let reception = store.take_picture(&pictures[n], now).unwrap();
        assert_eq!(reception, Reception::Accepted);
    }
    // The newest server gets no room, and the oldest one takes it.
    assert!(!store.wants_picture(pictures[3].hash(), now).unwrap());
    assert_eq!(
        store.take_picture(&pictures[3], now).unwrap(),
        Reception::Unwanted
    );
    assert!(store.wants_picture(pictures[0].hash(), now).unwrap());
    assert_eq!(
        store.take_picture(&pictures[0], now).unwrap(),
        Reception::Accepted
    );
    let shown = pictures.iter().map(|picture| has(&store, picture, now));
    assert_eq!(shown.collect::<Vec<_>>(), [true, true, false, false]);
}

#[test]
fn pictures_do_not_take_the_room_of_records() {
    let mut store = Store::in_memory(NET).unwrap().max_size(400 * 1024);
    let servers: Vec<_> = (1..=8).map(Server::new).collect();
    for (seed, server) in (1..).zip(&servers) {
        let picture = picture(seed, Size::List.max_bytes());
        introduce(&mut store, server, NOW);
        name(&mut store, server, NOW, GAME, &picture);
        store.take_picture(&picture, NOW).unwrap();
    }
    name(&mut store, &servers[0], NOW + 1, GAME, &picture(1, 100));
    for server in &servers {
        assert!(store.identity(server.id()).unwrap().is_some());
    }
}

#[test]
fn the_operator_blocks_a_picture_or_a_server_while_the_hub_runs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hub.db");
    assert!(PictureDesk::open(&path).is_err());
    let (server, shown) = (Server::new(1), picture(1, 100));
    let mut store = Store::open(&path, NET).unwrap();
    introduce(&mut store, &server, NOW);
    name(&mut store, &server, NOW, GAME, &shown);
    let desk = PictureDesk::open(&path).unwrap();
    for id in [shown.hash().0, server.id().0] {
        assert_eq!(
            store.take_picture(&shown, NOW).unwrap(),
            Reception::Accepted
        );
        let listed = desk.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].hash, shown.hash());
        assert_eq!(listed[0].servers, [server.id()]);

        desk.block(id).unwrap();
        assert_eq!(desk.blocked().unwrap(), [id]);
        assert!(!has(&store, &shown, NOW));
        assert!(!store.wants_picture(shown.hash(), NOW).unwrap());
        assert_eq!(store.missing_pictures(9, NOW).unwrap(), []);
        assert_eq!(
            store.take_picture(&shown, NOW).unwrap(),
            Reception::Unwanted
        );
        store.purge(NOW).unwrap();
        assert_eq!(desk.list().unwrap(), []);
        // The server itself stays in the list.
        assert_eq!(store.servers(None, 0, NOW).unwrap().servers.len(), 1);

        assert!(desk.allow(id).unwrap());
        assert!(!desk.allow(id).unwrap());
        assert!(store.wants_picture(shown.hash(), NOW).unwrap());
    }
}

async fn serve(hub: &Arc<Hub>) -> HttpPeer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let router = router(hub.clone());
    tokio::spawn(async move { axum::serve(listener, router).await });
    HttpPeer::new(address.parse().unwrap(), NET)
}

#[tokio::test]
async fn pictures_spread_from_hub_to_hub() {
    let new_hub = || Arc::new(Hub::new(Store::in_memory(NET).unwrap(), || NOW));
    let (a, b) = (new_hub(), new_hub());
    // Nobody has the first one.
    let (missing, shown) = (picture(1, 100), picture(2, Size::List.max_bytes()));
    let copy = shown.clone();
    a.with_store(move |store, now| {
        for (seed, picture) in [(1, &missing), (2, &copy)] {
            let server = Server::new(seed);
            introduce(store, &server, now);
            name(store, &server, now, GAME, picture);
        }
        store.take_picture(&copy, now)
    })
    .await
    .unwrap();
    let peer = serve(&a).await;
    pull(&b, "a", &peer).await.unwrap();
    pull_pictures(&b, &peer).await.unwrap();
    let left = b.with_store(move |store, now| {
        assert!(has(store, &shown, now));
        store.missing_pictures(9, now)
    });
    assert_eq!(left.await.unwrap(), [picture(1, 100).hash()]);
}

#[test]
fn only_a_join_screen_may_have_a_large_picture() {
    let (server, large) = (Server::new(1), picture(1, Size::Screen.max_bytes()));
    let mut store = Store::in_memory(NET).unwrap();
    introduce(&mut store, &server, NOW);
    name(&mut store, &server, NOW, GAME, &large);
    let reception = store.take_picture(&large, NOW).unwrap();
    assert_eq!(reception, Reception::Unwanted);

    let screen = JoinScreen {
        picture: Some(large.hash()),
        ..JoinScreen::default()
    };
    let profile = Draft {
        kind: profile::KIND.into(),
        tag: GAME.into(),
        body: screen.to_body(),
        ..server.draft(NOW, "one")
    };
    let profile = profile.sign(&server.key).unwrap();
    assert!(store.publish(&[profile.wire()], NOW).unwrap()[0].is_ok());
    let reception = store.take_picture(&large, NOW).unwrap();
    assert_eq!(reception, Reception::Accepted);
}
