//! Players and nodes that know one Hub and find the others.

use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

use crustline_client::finder::{Finder, Search};
use crustline_client::hub::HubClient;
use crustline_client::hub_list::HubList;
use crustline_core::announcement::Announcement;
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};
use crustline_hub::service::{self, Options};
use crustline_net::hub::HubAddress;
use crustline_net::identity::LocalIdentity;
use crustline_net::system_clock;
use crustline_node::hub_state::HubBoard;
use crustline_node::publisher::{Destinations, Details, HubSearch, Schedule, run};
use crustline_node::status::{self, Status};
use tempfile::TempDir;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

const NET: Network = Network(*b"nodetest");
const GAME: &str = "org.example.game";

struct TestHub {
    address: HubAddress,
    id: SubjectId,
    stop: oneshot::Sender<()>,
    task: JoinHandle<anyhow::Result<()>>,
    _dir: TempDir,
}

fn identity(dir: &TempDir, phrase: u8) -> LocalIdentity {
    let path = dir.path().join("test.identity");
    LocalIdentity::create(&path, NET, &Entropy::new([phrase; 32]), system_clock()).unwrap()
}

/// A port that stays free until its Hub starts. The system would choose one from
/// the range that it also uses for outgoing connections, and could take it back.
fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(21_000);
    loop {
        let port = NEXT.fetch_add(1, Ordering::Relaxed);
        if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
            return port;
        }
    }
}

impl TestHub {
    /// A Hub that knows only `peer`. No games means all games.
    async fn start(phrase: u8, peer: Option<&TestHub>, games: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let id = identity(&dir, phrase).id();
        let port = free_port();
        let address = HubAddress::from_parts("127.0.0.1", port).unwrap();
        let address = address.with_id(id);
        let options = Options {
            identity: dir.path().join("test.identity"),
            database: dir.path().join("hub.db"),
            listen: SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            plain_http: false,
            peers: peer.iter().map(|peer| peer.address.clone()).collect(),
            neighbours: 4,
            public_address: Some(address.clone()),
            allowed_networks: vec!["127.0.0.0/8".parse().unwrap()],
            games: games.iter().map(|game| game.to_string()).collect(),
            sync_interval: Duration::from_millis(100),
            mirrors: Vec::new(),
            approved_keys: Vec::new(),
            outside: Vec::new(),
            mirror_data: dir.path().join("mirror"),
        };
        let (stop, stopped) = oneshot::channel();
        let stopped = async { drop(stopped.await) };
        let task = service::start(options, stopped).await.unwrap();
        Self {
            address,
            id,
            stop,
            task,
            _dir: dir,
        }
    }

    fn client(&self) -> HubClient {
        HubClient::new(self.address.clone(), NET)
    }

    async fn stop(self) {
        drop(self.stop);
        self.task.await.unwrap().unwrap();
    }

    /// Waits until this Hub tells others about so many Hubs, with itself.
    async fn wait_until_it_names(&self, count: usize) {
        let client = self.client();
        eventually("the Hubs know each other", async || {
            Ok(client.hubs().await?.len() >= count)
        })
        .await;
    }
}

async fn eventually(what: &str, condition: impl AsyncFn() -> anyhow::Result<bool>) {
    let mut failure = None;
    for _ in 0..200 {
        match condition().await {
            Ok(true) => return,
            Ok(false) => failure = None,
            // A busy machine may not answer in time.
            Err(error) => failure = Some(error),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timeout: {what}, {failure:?}");
}

fn finder(list: &Path) -> Finder {
    let allowed = vec!["127.0.0.0/8".parse().unwrap()];
    Finder::new(NET, allowed, HubList::open(list).unwrap())
}

fn ids(hubs: &[HubClient]) -> Vec<SubjectId> {
    let mut ids: Vec<_> = hubs.iter().map(|hub| hub.id().unwrap()).collect();
    ids.sort_by_key(|id| id.0);
    ids
}

fn ids_of(hubs: &[&TestHub]) -> Vec<SubjectId> {
    let mut ids: Vec<_> = hubs.iter().map(|hub| hub.id).collect();
    ids.sort_by_key(|id| id.0);
    ids
}

#[tokio::test]
async fn a_player_who_knew_one_hub_does_not_need_it_any_more() {
    let dir = tempfile::tempdir().unwrap();
    let list = dir.path().join("hubs.txt");
    let first = TestHub::start(1, None, &[]).await;
    let second = TestHub::start(2, Some(&first), &[]).await;
    let other_game = TestHub::start(3, Some(&first), &["org.example.other"]).await;
    first.wait_until_it_names(3).await;

    let present = [first.client()];
    let search = || Search {
        present: &present,
        game: Some(GAME),
        wanted: 5,
        ..Search::default()
    };
    let found = finder(&list).find(search()).await.unwrap();
    assert_eq!(ids(&found), [second.id], "only this one has the game");

    // Not even with the first Hub gone, and in a new program.
    let mut finder = finder(&list);
    finder.remember(&present).unwrap();
    first.stop().await;
    let search = Search {
        wanted: 5,
        ..Search::default()
    };
    let found = finder.find(search).await.unwrap();
    assert_eq!(ids(&found), ids_of(&[&second, &other_game]));
}

/// A game server names Hubs that do not know each other.
#[tokio::test]
async fn a_hint_is_checked_before_it_is_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hubs.txt");
    let (hub, other) = (
        TestHub::start(1, None, &[]).await,
        TestHub::start(2, None, &[]).await,
    );
    let impostor = hub.address.clone().with_id(SubjectId([9; 32]));
    let hints = vec![impostor, other.address.clone()];
    finder(&path).learn(&[], hints.clone()).await.unwrap();
    let list = HubList::open(&path).unwrap();
    assert_eq!(list.addresses(), std::slice::from_ref(&other.address));

    // Without permission, nobody is sent into the local network.
    let path = dir.path().join("none.txt");
    let mut careful = Finder::new(NET, Vec::new(), HubList::open(&path).unwrap());
    careful.learn(&[], hints).await.unwrap();
    assert!(HubList::open(&path).unwrap().is_empty());
}

#[tokio::test]
async fn a_server_moves_to_other_hubs_when_some_disappear() {
    let dir = tempfile::tempdir().unwrap();
    let list = dir.path().join("hubs.txt");
    let first = TestHub::start(1, None, &[]).await;
    let mut hubs = vec![TestHub::start(2, Some(&first), &[]).await];
    hubs.push(TestHub::start(3, Some(&first), &[]).await);
    hubs.push(TestHub::start(4, Some(&first), &[]).await);
    first.wait_until_it_names(4).await;

    let mut server = identity(&dir, 7);
    let id = server.id();
    let board = Arc::new(HubBoard::default());
    let destinations = Destinations {
        pictures: Arc::default(),
        chosen: vec![first.client()],
        search: Some(HubSearch {
            finder: finder(&list),
            wanted: 3,
        }),
        board: board.clone(),
    };
    let schedule = Schedule {
        renewal: Duration::from_millis(200),
        spacing: Duration::from_millis(100),
        move_spacing: Duration::from_millis(100),
        retry: Duration::from_millis(50),
        patience: Duration::from_millis(500),
        search: Duration::from_millis(200),
        farewell: Duration::from_secs(5),
        ..Schedule::default()
    };
    let (stop, stopped) = oneshot::channel::<()>();
    let node = tokio::spawn(async move {
        let announcement = Announcement {
            name: "one".into(),
            game: GAME.into(),
            endpoints: Vec::new(),
            players: 0,
            max_players: 8,
            queue: 0,
            compat: None,
            about: Default::default(),
            project: None,
            has_join_screen: false,
        };
        let reports = status::fixed(Status {
            name: "one".into(),
            players: 0,
            max_players: 8,
            ..Default::default()
        });
        let stopped = async { drop(stopped.await) };
        run(
            &mut server,
            &announcement,
            &Details::default(),
            reports,
            destinations,
            schedule,
            stopped,
        )
        .await
    });
    let allowed = ["127.0.0.0/8".parse().unwrap()];
    let shown = || -> Vec<_> {
        let hubs = board.for_players(None, &allowed, system_clock());
        hubs.iter().map(|hub| hub.id().unwrap()).collect()
    };
    eventually(
        "three Hubs show the server",
        async || Ok(shown().len() == 3),
    )
    .await;
    assert_eq!(shown()[0], first.id);

    // One that was found is replaced, and one that was chosen as well.
    let lost = shown()[1];
    let index = hubs.iter().position(|hub| hub.id == lost).unwrap();
    hubs.remove(index).stop().await;
    let is_moved = async || Ok(shown().len() == 3 && !shown().contains(&lost));
    eventually("another Hub shows the server", is_moved).await;
    first.stop().await;
    hubs.push(TestHub::start(5, Some(&hubs[0]), &[]).await);
    let new = hubs[2].id;
    eventually("the new Hub shows the server", async || {
        Ok(shown().len() == 3 && shown().contains(&new))
    })
    .await;
    // The owner chose this one, so it stays on the board.
    assert_eq!(board.hubs().len(), 4);

    // All of them hear that the server stops.
    stop.send(()).unwrap();
    node.await.unwrap().unwrap();
    for hub in &hubs {
        let mut servers = Vec::new();
        let deliver = |page| servers.extend(page);
        hub.client().servers(None, deliver).await.unwrap();
        assert!(servers.is_empty(), "{id:?} is still listed");
    }
}
