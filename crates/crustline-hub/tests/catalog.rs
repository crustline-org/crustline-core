mod common;

use common::{NET, NOW, Server};
use crustline_core::announcement::Announcement;
use crustline_core::cbor::Value;
use crustline_core::project::{self, Project};
use crustline_core::record::Record;
use crustline_core::verifier::Verifier;
use crustline_hub::store::{CatalogPage, Scope, Store};

fn listed(server: &Server, game: &str) -> Record {
    let announcement = Announcement {
        name: "A server".into(),
        game: game.into(),
        endpoints: Vec::new(),
        players: 0,
        max_players: 8,
        queue: 0,
        compat: None,
        about: Default::default(),
        project: None,
        has_join_screen: false,
    };
    let mut draft = server.draft(NOW, "");
    draft.tag = game.into();
    draft.body = announcement.to_body();
    draft.sign(&server.key).unwrap()
}

fn store_with(servers: &[Server], game: impl Fn(usize) -> &'static str) -> Store {
    let mut store = Store::in_memory(NET).unwrap();
    for (index, server) in servers.iter().enumerate() {
        let announcement = listed(server, game(index));
        for record in [server.inception(), server.delegation(), announcement] {
            publish(&mut store, &record);
        }
    }
    store
}

fn publish(store: &mut Store, record: &Record) {
    assert!(store.publish(&[record.wire()], NOW).unwrap()[0].is_ok());
}

fn list(store: &Store, game: Option<&str>) -> Vec<CatalogPage> {
    let mut pages = Vec::new();
    let mut after = 0;
    loop {
        let page = store.servers(game, after, NOW).unwrap();
        let next = page.next;
        pages.push(page);
        match next {
            Some(next) => after = next,
            None => return pages,
        }
    }
}

fn count(store: &Store, game: Option<&str>) -> usize {
    list(store, game)
        .iter()
        .map(|page| page.servers.len())
        .sum()
}

#[test]
fn a_client_can_verify_every_listed_server() {
    let servers: Vec<_> = (0..40).map(Server::new).collect();
    let store = store_with(&servers, |_| "chess");
    let pages = list(&store, None);
    assert!(pages.len() > 1);
    let mut found = Vec::new();
    for server in pages.iter().flat_map(|page| &page.servers) {
        let mut verifier = Verifier::new(NET);
        for wire in [&server.inception, &server.delegation] {
            assert!(verifier.process(wire, NOW).is_ok());
        }
        let record = verifier.process(&server.announcement, NOW).ok().unwrap();
        assert_eq!(Announcement::from_record(&record).unwrap().game, "chess");
        found.push(record.subject_id());
    }
    let expected: Vec<_> = servers.iter().map(Server::id).collect();
    assert_eq!(found, expected);
}

#[test]
fn the_catalog_can_be_limited_to_a_game() {
    let servers: Vec<_> = (0..40).map(Server::new).collect();
    let store = store_with(&servers, |index| {
        ["chess", "go"][usize::from(index % 4 == 0)]
    });
    assert_eq!(count(&store, Some("go")), 10);
    assert_eq!(count(&store, Some("chess")), 30);
    assert_eq!(count(&store, Some("other")), 0);
    assert_eq!(count(&store, None), 40);
}

#[test]
fn servers_leave_the_catalog() {
    let servers: Vec<_> = (0..3).map(Server::new).collect();
    let mut store = store_with(&servers, |_| "chess");
    let mut deletion = servers[0].draft(NOW + 1, "");
    deletion.deleted = true;
    deletion.tag = b"chess".to_vec();
    deletion.body = Value::Map(Vec::new());
    publish(&mut store, &deletion.sign(&servers[0].key).unwrap());
    // A second delegation of the same generation makes the slot disputed.
    let rival = servers[1].delegation_with(&["announce", "token"], 90);
    assert!(store.publish(&[rival.wire()], NOW).unwrap()[0].is_err());
    assert_eq!(count(&store, None), 1);

    let end = listed(&servers[2], "chess").expires();
    let page = store.servers(None, 0, end).unwrap();
    assert!(page.servers.is_empty());
}

#[test]
fn projects_are_listed_by_game() {
    let servers: Vec<_> = (0..8).map(Server::new).collect();
    let mut store = store_with(&servers, |_| "chess");
    for (index, server) in servers.iter().enumerate() {
        let game = ["chess", "go"][index % 2];
        let project = Project {
            name: "A project".into(),
            game: game.into(),
            servers: vec![server.id(); 150],
            about: Default::default(),
        };
        let mut draft = server.draft(NOW, "");
        draft.kind = project::KIND.into();
        draft.tag = game.into();
        draft.body = project.to_body();
        publish(&mut store, &draft.sign(&server.key).unwrap());
    }
    let count = |store: &Store, game| {
        let (mut found, mut after) = (0, 0);
        loop {
            let page = store.projects(game, after, NOW).unwrap();
            assert!(!page.servers.is_empty() || page.next.is_none());
            found += page.servers.len();
            match page.next {
                Some(next) => after = next,
                None => return found,
            }
        }
    };
    assert_eq!(count(&store, None), 8);
    assert_eq!(count(&store, Some("go")), 4);
    assert_eq!(count(&store, Some("other")), 0);
    // They are not servers.
    assert_eq!(store.servers(None, 0, NOW).unwrap().servers.len(), 8);
    store.set_scope(Scope::new(["go".to_owned()])).unwrap();
    assert_eq!(count(&store, None), 4);
}
