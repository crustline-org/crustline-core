//! A node, two independent Hubs and a client, connected over HTTP.

use std::io::ErrorKind;
use std::mem;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use crustline_client::catalog::{Catalog, merge};
use crustline_client::gather::{Answer, Outcome, Question, gather};
use crustline_client::hub::{Entry, HubClient};
use crustline_core::Code;
use crustline_core::announcement::Announcement;
use crustline_core::phrase::Entropy;
use crustline_core::picture::{Picture, Size};
use crustline_core::profile::JoinScreen;
use crustline_core::project::Project;
use crustline_core::record::Network;
use crustline_hub::http::{Hub, router};
use crustline_hub::store::Store;
use crustline_net::hello;
use crustline_net::hub::HubAddress;
use crustline_net::identity::LocalIdentity;
use crustline_net::server::{Limits, serve};
use crustline_net::system_clock;
use crustline_net::tls::Certificate;
use crustline_node::publisher::{Destinations, Details, Schedule, run};
use crustline_node::query::{Query, Timing};
use crustline_node::status::{self, Reports, Status};
use encoding_rs::WINDOWS_1251;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt, copy};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

const NET: Network = Network(*b"nodetest");
const PATIENCE: Duration = Duration::from_secs(10);
/// Between two announcements of a node.
const SPACING: Duration = Duration::from_millis(300);

/// A Hub that can be switched off and on.
struct TestHub {
    client: HubClient,
    is_on: Arc<AtomicBool>,
    late: Arc<Late>,
}

/// Records that arrive right after the next question about an identity.
struct Late {
    hub: Arc<Hub>,
    records: Mutex<Vec<Vec<u8>>>,
}

impl TestHub {
    async fn start() -> Self {
        let hub = Arc::new(Hub::new(Store::in_memory(NET).unwrap(), system_clock));
        let is_on = Arc::new(AtomicBool::new(true));
        let late = Arc::new(Late {
            hub: hub.clone(),
            records: Mutex::default(),
        });
        let router = router(hub)
            .layer(from_fn_with_state(is_on.clone(), switch))
            .layer(from_fn_with_state(late.clone(), publish_late));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("https://{}", listener.local_addr().unwrap());
        let dir = tempfile::tempdir().unwrap();
        let entropy = crustline_net::identity::new_entropy().unwrap();
        let path = dir.path().join("hub.identity");
        let identity = LocalIdentity::create(&path, NET, &entropy, system_clock()).unwrap();
        let certificate = Certificate::generate().unwrap();
        let router = router.merge(hello::router(&identity, certificate.channel()));
        let limits = Limits {
            connections: 100,
            ..Limits::default()
        };
        let stop = std::future::pending();
        tokio::spawn(serve(listener, certificate, router, limits, stop));
        let address: HubAddress = address.parse().unwrap();
        let client = HubClient::new(address.with_id(identity.id()), NET);
        Self {
            client,
            is_on,
            late,
        }
    }

    fn client(&self) -> HubClient {
        HubClient::new(self.client.address().clone(), NET)
    }

    fn switch(&self, is_on: bool) {
        self.is_on.store(is_on, Ordering::Relaxed);
    }

    async fn projects(&self) -> Vec<Entry> {
        let mut projects = Vec::new();
        let deliver = |page| projects.extend(page);
        self.client.projects(None, deliver).await.unwrap();
        projects
    }

    async fn servers(&self) -> Vec<Entry> {
        let mut servers = Vec::new();
        let deliver = |page| servers.extend(page);
        self.client.servers(None, deliver).await.unwrap();
        servers
    }

    /// Waits until the Hub lists exactly these many servers.
    async fn wait_for(&self, count: usize) {
        let wait = async {
            while self.servers().await.len() != count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(PATIENCE, wait).await.unwrap();
    }
}

async fn switch(State(is_on): State<Arc<AtomicBool>>, request: Request, next: Next) -> Response {
    if is_on.load(Ordering::Relaxed) {
        next.run(request).await
    } else {
        StatusCode::SERVICE_UNAVAILABLE.into_response()
    }
}

async fn publish_late(State(late): State<Arc<Late>>, request: Request, next: Next) -> Response {
    let is_identity = request.uri().path().starts_with("/crustline/v1/id/");
    let response = next.run(request).await;
    if is_identity {
        let records = mem::take(&mut *late.records.lock().unwrap());
        let publish = move |store: &mut Store, now| {
            let wires: Vec<_> = records.iter().map(Vec::as_slice).collect();
            store.publish(&wires, now)
        };
        late.hub.with_store(publish).await.unwrap();
    }
    response
}

struct RunningNode {
    stop: oneshot::Sender<()>,
    task: JoinHandle<LocalIdentity>,
}

impl RunningNode {
    fn start(identity: LocalIdentity, name: &str, hubs: &[&TestHub]) -> Self {
        Self::announcing(identity, announcement(name), hubs)
    }

    fn announcing(identity: LocalIdentity, announcement: Announcement, hubs: &[&TestHub]) -> Self {
        let reports = status::fixed(Status {
            name: announcement.name.clone(),
            players: announcement.players,
            max_players: announcement.max_players,
            ..Status::default()
        });
        Self::reporting(identity, announcement, reports, hubs)
    }

    fn reporting(
        identity: LocalIdentity,
        announcement: Announcement,
        reports: Reports,
        hubs: &[&TestHub],
    ) -> Self {
        Self::detailed(
            identity,
            announcement,
            Details::default(),
            Vec::new(),
            reports,
            hubs,
        )
    }

    fn detailed(
        mut identity: LocalIdentity,
        announcement: Announcement,
        details: Details,
        pictures: Vec<Picture>,
        reports: Reports,
        hubs: &[&TestHub],
    ) -> Self {
        let (stop, stopped) = oneshot::channel();
        let hubs: Vec<_> = hubs.iter().map(|hub| hub.client()).collect();
        let schedule = Schedule {
            renewal: Duration::from_secs(300),
            spacing: SPACING,
            move_spacing: SPACING,
            retry: Duration::from_millis(50),
            farewell: Duration::from_secs(1),
            ..Schedule::default()
        };
        let task = tokio::spawn(async move {
            let stopped = async { drop(stopped.await) };
            let destinations = Destinations {
                pictures: pictures.into(),
                chosen: hubs,
                search: None,
                board: Arc::default(),
            };
            run(
                &mut identity,
                &announcement,
                &details,
                reports,
                destinations,
                schedule,
                stopped,
            )
            .await
            .unwrap();
            identity
        });
        Self { stop, task }
    }

    async fn stop(self) -> LocalIdentity {
        self.stop.send(()).unwrap();
        self.task.await.unwrap()
    }
}

fn announcement(name: &str) -> Announcement {
    Announcement {
        name: name.into(),
        game: "org.example.game".into(),
        endpoints: Vec::new(),
        players: 0,
        max_players: 8,
        queue: 0,
        compat: None,
        about: Default::default(),
        project: None,
        has_join_screen: false,
    }
}

fn entropy() -> Entropy {
    Entropy::new([7; 32])
}

fn new_identity(dir: &TempDir) -> LocalIdentity {
    let path = dir.path().join("server.identity");
    LocalIdentity::create(&path, NET, &entropy(), system_clock()).unwrap()
}

fn names(catalog: &Catalog) -> Vec<&str> {
    let servers = catalog.servers.iter();
    servers
        .map(|server| server.announcement.name.as_str())
        .collect()
}

/// Experiments E1 and E2 of the roadmap, on one machine.
#[tokio::test]
async fn a_server_is_found_through_two_hubs() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (TestHub::start().await, TestHub::start().await);
    let identity = new_identity(&dir);
    let id = identity.id();
    let node = RunningNode::start(identity, "one", &[&a, &b]);
    a.wait_for(1).await;
    b.wait_for(1).await;
    let answers = [a.servers().await, b.servers().await];
    let catalog = merge(NET, &answers, system_clock());
    assert_eq!(names(&catalog), ["one"]);
    assert_eq!(catalog.servers[0].id, id);
    assert_eq!(catalog.servers[0].hubs.len(), 2);
    assert_eq!(catalog.refused, []);
    assert_eq!(a.client.server(id).await.unwrap(), answers[0][0]);

    // The server leaves both catalogs as soon as it stops.
    node.stop().await;
    a.wait_for(0).await;
    b.wait_for(0).await;
}

#[tokio::test]
async fn the_hubs_get_the_pictures_and_the_join_screen_of_a_server() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (TestHub::start().await, TestHub::start().await);
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x01\0\0\0\x01";
    let picture = Picture::new(png.to_vec(), Size::List).unwrap();
    let large = [png, &[0; 200 * 1024][..]].concat();
    let large = Picture::new(large, Size::Screen).unwrap();
    // Nothing names this one, so no Hub wants it.
    let other = Picture::new([png, &b"other"[..]].concat(), Size::List).unwrap();
    let mut announcement = announcement("one");
    announcement.about.picture = Some(picture.hash());
    announcement.has_join_screen = true;
    let screen = JoinScreen {
        title: Some("Welcome".into()),
        picture: Some(large.hash()),
        ..JoinScreen::default()
    };
    let details = Details {
        join_screen: Some(screen.clone()),
        ..Details::default()
    };
    let node = RunningNode::detailed(
        new_identity(&dir),
        announcement,
        details,
        vec![other.clone(), picture.clone(), large.clone()],
        status::fixed(Status::default()),
        &[&a, &b],
    );
    for hub in [&a, &b] {
        let get = async |picture: &Picture, size| {
            let found = hub.client.picture(picture.hash(), size).await.unwrap();
            found.as_ref() == Some(picture)
        };
        let wait = async {
            // The last one that the node gives.
            while !get(&large, Size::Screen).await {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(PATIENCE, wait).await.unwrap();
        assert!(get(&picture, Size::List).await);
        assert!(!get(&large, Size::List).await, "it is too large for a list");
        assert!(!get(&other, Size::List).await);

        let catalog = merge(NET, &[hub.servers().await], system_clock());
        let server = &catalog.servers[0];
        assert_eq!(server.announcement.about.picture, Some(picture.hash()));
        assert_eq!(server.join_screen, None, "nobody has asked for it");
        let entry = hub.client.server_with_profile(server.id).await.unwrap();
        let catalog = merge(NET, &[vec![entry]], system_clock());
        assert_eq!(catalog.servers[0].join_screen.as_ref(), Some(&screen));
    }
    node.stop().await;
}

#[tokio::test]
async fn a_project_has_only_servers_that_both_sides_name() {
    let hub = TestHub::start().await;
    let dirs: Vec<_> = (0..4).map(|_| tempfile::tempdir().unwrap()).collect();
    let identities = dirs.iter().zip(1..).map(|(dir, seed)| {
        let path = dir.path().join("server.identity");
        LocalIdentity::create(&path, NET, &Entropy::new([seed; 32]), system_clock()).unwrap()
    });
    let [leader, member, intruder, unwilling]: [_; 4] =
        identities.collect::<Vec<_>>().try_into().ok().unwrap();
    let id = leader.id();
    let project = Project {
        name: "Bay".into(),
        game: "org.example.game".into(),
        servers: vec![id, member.id(), unwilling.id()],
        about: Default::default(),
    };
    let claim = |name: &str| Announcement {
        project: Some(id),
        ..announcement(name)
    };
    let reports = status::fixed(Status {
        name: "leader".into(),
        ..Status::default()
    });
    let nodes = [
        RunningNode::detailed(
            leader,
            claim("leader"),
            Details {
                project: Some(project.clone()),
                ..Details::default()
            },
            Vec::new(),
            reports,
            &[&hub],
        ),
        RunningNode::announcing(member, claim("member"), &[&hub]),
        RunningNode::announcing(intruder, claim("intruder"), &[&hub]),
        RunningNode::start(unwilling, "unwilling", &[&hub]),
    ];
    hub.wait_for(4).await;
    let everything = [hub.servers().await, hub.projects().await].concat();
    let catalog = merge(NET, &[everything], system_clock());
    assert_eq!(catalog.refused, []);
    let [listed] = &catalog.projects[..] else {
        panic!("one project is listed");
    };
    assert_eq!((listed.id, &listed.project), (id, &project));
    let mut inside: Vec<_> = catalog.servers.iter().collect();
    inside.retain(|server| catalog.project_of(server).is_some());
    let mut inside: Vec<_> = inside
        .iter()
        .map(|server| server.announcement.name.as_str())
        .collect();
    inside.sort_unstable();
    assert_eq!(inside, ["leader", "member"]);

    // A project stays together while the server that leads it is away. Without
    // any server, it is not listed.
    let [leader, member, ..] = nodes;
    leader.stop().await;
    let servers = async || [hub.servers().await, hub.projects().await].concat();
    let catalog = merge(NET, &[servers().await], system_clock());
    assert_eq!(catalog.projects.len(), 1);
    member.stop().await;
    let catalog = merge(NET, &[servers().await], system_clock());
    assert_eq!((catalog.projects.len(), catalog.servers.len()), (0, 2));
}

#[tokio::test]
async fn a_hub_that_is_down_does_not_delay_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (TestHub::start().await, TestHub::start().await);
    a.switch(false);
    let node = RunningNode::start(new_identity(&dir), "one", &[&a, &b]);
    b.wait_for(1).await;
    a.switch(true);
    a.wait_for(1).await;
    a.switch(false);
    // Stopping ends in time although one Hub does not answer.
    tokio::time::timeout(PATIENCE, node.stop()).await.unwrap();
    b.wait_for(0).await;
}

/// The second half of experiment E2.
#[tokio::test]
async fn a_hub_cannot_change_a_record() {
    let dir = tempfile::tempdir().unwrap();
    let hub = TestHub::start().await;
    let _node = RunningNode::start(new_identity(&dir), "one", &[&hub]);
    hub.wait_for(1).await;
    let honest = hub.servers().await;
    let mut forged = honest.clone();
    let wire = &mut forged[0].announcements[0];
    let place = wire.windows(3).position(|part| part == b"one").unwrap();
    wire[place..place + 3].copy_from_slice(b"two");
    let catalog = merge(NET, &[forged, honest], system_clock());
    assert_eq!(names(&catalog), ["one"]);
    assert_eq!(catalog.refused, [(0, Code::BadSignature)]);
}

/// Experiment E4: the phrase alone brings the ServerID to a new machine, and
/// the old machine loses its right to speak for the server.
#[tokio::test]
async fn the_phrase_moves_a_server_to_another_machine() {
    let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, b) = (TestHub::start().await, TestHub::start().await);
    let path = old.path().join("server.identity");
    let hour_ago = system_clock() - 3_600_000;
    let first = LocalIdentity::create(&path, NET, &entropy(), hour_ago).unwrap();
    let id = first.id();
    let phrase = entropy().to_phrase();
    drop(first);
    let first = LocalIdentity::open(&path).unwrap();
    assert_eq!(first.id(), id);
    let _old_node = RunningNode::start(first, "old", &[&a, &b]);
    a.wait_for(1).await;
    b.wait_for(1).await;
    let before = b.servers().await;

    let restored = Entropy::from_phrase(&phrase).unwrap();
    let path = new.path().join("server.identity");
    let second = LocalIdentity::create(&path, NET, &restored, system_clock()).unwrap();
    assert_eq!(second.id(), id);
    let _new_node = RunningNode::start(second, "new", &[&a]);
    let wait = async {
        while names(&merge(NET, &[a.servers().await], system_clock())) != ["new"] {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(PATIENCE, wait).await.unwrap();

    // Hub b has not heard of the new key yet, and still lists the old one.
    let catalog = merge(NET, &[before, a.servers().await], system_clock());
    assert_eq!(names(&catalog), ["new"]);
    assert_eq!(catalog.refused, [(0, Code::BadChain)]);
}

/// A client reads the identity and the announcement one after the other.
#[tokio::test]
async fn a_key_may_be_replaced_while_a_client_reads() {
    let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let hub = TestHub::start().await;
    let create = |dir: &TempDir, now| {
        let path = dir.path().join("server.identity");
        LocalIdentity::create(&path, NET, &entropy(), now).unwrap()
    };
    let now = system_clock();
    let first = create(&old, now - 3_600_000);
    let _old_node = RunningNode::start(first, "old", &[&hub]);
    hub.wait_for(1).await;
    let mut second = create(&new, now);
    let announced = second.announce(&announcement("new"), now + 1000).unwrap();
    let records = second.records().into_iter().chain([&announced]);
    *hub.late.records.lock().unwrap() = records.map(|record| record.wire().to_vec()).collect();

    let found = hub.client.server(second.id()).await.unwrap();
    let catalog = merge(NET, &[vec![found]], system_clock());
    assert_eq!(names(&catalog), ["new"]);
}

fn status(players: u64) -> Status {
    Status {
        name: "one".into(),
        players,
        max_players: 50,
        ..Status::default()
    }
}

impl TestHub {
    /// The name and the players of the only server, if there is one.
    async fn shown(&self) -> Option<(String, u64, u64)> {
        let catalog = merge(NET, &[self.servers().await], system_clock());
        let server = &catalog.servers.first()?.announcement;
        Some((server.name.clone(), server.players, server.max_players))
    }

    async fn wait_until_shown(&self, name: &str, players: u64) {
        let wait = async {
            while self.shown().await != Some((name.into(), players, 50)) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(PATIENCE, wait).await.unwrap();
    }
}

#[tokio::test]
async fn the_catalog_follows_the_game() {
    let dir = tempfile::tempdir().unwrap();
    let hub = TestHub::start().await;
    let (game, reports) = watch::channel(None);
    let identity = new_identity(&dir);
    let node = RunningNode::reporting(identity, announcement(""), reports, &[&hub]);
    tokio::time::sleep(SPACING).await;
    assert_eq!(hub.shown().await, None);

    game.send_replace(Some(status(1)));
    hub.wait_until_shown("one", 1).await;
    game.send_replace(Some(status(2)));
    hub.wait_until_shown("one", 2).await;

    // A game that stopped is not listed, and comes back by itself.
    game.send_replace(None);
    hub.wait_for(0).await;
    game.send_replace(Some(status(0)));
    hub.wait_until_shown("one", 0).await;

    // Without further reports, the last one stays valid.
    drop(game);
    tokio::time::sleep(SPACING).await;
    hub.wait_until_shown("one", 0).await;
    node.stop().await;
    hub.wait_for(0).await;
}

#[tokio::test]
async fn players_who_come_and_go_do_not_flood_the_hubs() {
    let dir = tempfile::tempdir().unwrap();
    let hub = TestHub::start().await;
    let (game, reports) = watch::channel(Some(status(0)));
    let identity = new_identity(&dir);
    let _node = RunningNode::reporting(identity, announcement(""), reports, &[&hub]);
    hub.wait_until_shown("one", 0).await;
    let start = Instant::now();
    let (mut versions, mut last) = (0, hub.servers().await);
    for players in 1.. {
        game.send_replace(Some(status(players)));
        tokio::time::sleep(Duration::from_millis(5)).await;
        let current = hub.servers().await;
        versions += u32::from(current != last);
        last = current;
        if start.elapsed() > 4 * SPACING {
            break;
        }
    }
    let most = start.elapsed().as_millis() / SPACING.as_millis() + 1;
    assert!(
        (2..=most).contains(&versions.into()),
        "{versions} of {most}"
    );
}

/// Answers like a game server, with this name and so many players.
async fn answer(game: &UdpSocket, name: &[u8], players: u16) {
    let mut question = [0; 64];
    let (length, node) = loop {
        match game.recv_from(&mut question).await {
            // Windows tells a socket here that nobody waited for its last answer.
            // The question for another game, which this one does not know.
            Ok((length, _)) if !question[..length].starts_with(b"SAMP") => {}
            Err(error) if error.kind() == ErrorKind::ConnectionReset => {}
            result => break result.unwrap(),
        }
    };
    let mut answer = question[..length].to_vec();
    assert_eq!((&answer[..4], &answer[10..]), (&b"SAMP"[..], &b"i"[..]));
    answer.push(0);
    answer.extend(players.to_le_bytes());
    answer.extend(50_u16.to_le_bytes());
    for text in [name, b"Mode", b"Language"] {
        answer.extend((text.len() as u32).to_le_bytes());
        answer.extend(text);
    }
    game.send_to(&answer, node).await.unwrap();
}

#[tokio::test]
async fn a_game_server_is_asked_for_its_name_and_players() {
    let dir = tempfile::tempdir().unwrap();
    let hub = TestHub::start().await;
    let game = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let query = Query {
        host: "127.0.0.1".into(),
        port: game.local_addr().unwrap().port(),
        name: None,
        encoding: WINDOWS_1251,
        timing: Timing {
            interval: Duration::from_millis(20),
            timeout: Duration::from_millis(200),
            patience: Duration::from_millis(500),
        },
    };
    let (sender, reports) = watch::channel(None);
    let query = tokio::spawn(async move { query.run(sender).await });
    let identity = new_identity(&dir);
    let node = RunningNode::reporting(identity, announcement(""), reports, &[&hub]);

    let moscow = b"\xcc\xee\xf1\xea\xe2\xe0";
    let play = async |players| {
        tokio::select! {
            () = async { loop { answer(&game, moscow, players).await } } => {}
            () = hub.wait_until_shown("Москва", players.into()) => {}
        }
    };
    play(3).await;
    play(7).await;
    // The game stops.
    hub.wait_for(0).await;
    play(1).await;

    // Nobody asks the game any more when the node has stopped.
    node.stop().await;
    tokio::time::timeout(PATIENCE, query)
        .await
        .unwrap()
        .unwrap();
}

/// Even if the node had no chance to say goodbye before.
#[tokio::test]
async fn a_server_that_changes_its_game_leaves_the_old_list() {
    let dir = tempfile::tempdir().unwrap();
    let hub = TestHub::start().await;
    let node = RunningNode::start(new_identity(&dir), "one", &[&hub]);
    hub.wait_for(1).await;
    let before = hub.servers().await;
    node.task.abort();
    assert!(node.task.await.is_err());

    let identity = LocalIdentity::open(&dir.path().join("server.identity")).unwrap();
    let id = identity.id();
    let mut moved = announcement("two");
    moved.game = "org.example.other".into();
    let _node = RunningNode::announcing(identity, moved, &[&hub]);
    let wait = async {
        while names(&merge(NET, &[hub.servers().await], system_clock())) != ["two"] {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(PATIENCE, wait).await.unwrap();

    // The deletion also reaches a client whose other Hub is behind.
    let current = hub.client.server(id).await.unwrap();
    let catalog = merge(NET, &[before, vec![current]], system_clock());
    assert_eq!(names(&catalog), ["two"]);
}

#[test]
fn one_moment_is_never_signed_twice() {
    let dir = tempfile::tempdir().unwrap();
    let mut identity = new_identity(&dir);
    let now = system_clock();
    let first = identity.announce(&announcement("one"), now).unwrap();
    drop(identity);
    let mut identity = LocalIdentity::open(&dir.path().join("server.identity")).unwrap();
    let second = identity.withdraw("org.example.game", now).unwrap();
    assert_eq!((first.ts(), second.ts()), (now, now + 1));
    let an_hour_back = now - 3_600_000;
    assert!(identity.withdraw("org.example.game", an_hour_back).is_err());
}

#[test]
fn an_identity_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    new_identity(&dir);
    let path = dir.path().join("server.identity");
    let other = LocalIdentity::create(&path, NET, &Entropy::new([8; 32]), system_clock());
    assert!(other.is_err());
}

/// More than one page of the catalog.
const MANY: u8 = 100;

async fn publish_many(hubs: &[&TestHub]) {
    let dir = tempfile::tempdir().unwrap();
    let mut records = Vec::new();
    for number in 0..MANY {
        let path = dir.path().join(number.to_string());
        let entropy = Entropy::new([number; 32]);
        let mut server = LocalIdentity::create(&path, NET, &entropy, system_clock()).unwrap();
        let announced = server.announce(&announcement("many"), system_clock());
        records.extend(server.records().map(Clone::clone));
        records.push(announced.unwrap());
    }
    for hub in hubs {
        for batch in records.chunks(30) {
            let batch: Vec<_> = batch.iter().collect();
            hub.client.publish(&batch).await.unwrap();
        }
        assert_eq!(hub.servers().await.len(), usize::from(MANY));
    }
}

impl TestHub {
    /// A way to the Hub on which the first `broken` connections pass on so many
    /// bytes of the answers and then hang without closing.
    async fn behind_stalls(&self, bytes: u64, broken: usize) -> HubClient {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("https://{}", listener.local_addr().unwrap());
        let hub = self.client.address().to_string();
        let hub = hub.trim_start_matches("https://").to_string();
        tokio::spawn(async move {
            let mut broken = broken;
            loop {
                let (client, _) = listener.accept().await.unwrap();
                let server = TcpStream::connect(&hub).await.unwrap();
                let limit = if broken > 0 { bytes } else { u64::MAX };
                broken = broken.saturating_sub(1);
                tokio::spawn(async move {
                    let (mut requests, mut to_client) = client.into_split();
                    let (answers, mut to_server) = server.into_split();
                    let forward = copy(&mut requests, &mut to_server);
                    let answer = async {
                        copy(&mut answers.take(limit), &mut to_client).await?;
                        to_client.flush().await?;
                        std::future::pending::<std::io::Result<u64>>().await
                    };
                    let _ = tokio::join!(forward, answer);
                });
            }
        });
        let address: HubAddress = address.parse().unwrap();
        let id = self.client.id().unwrap();
        HubClient::new(address.with_id(id), NET)
    }
}

/// The address of a port that nobody listens on.
async fn closed() -> HubClient {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("https://{}", listener.local_addr().unwrap());
    HubClient::new(address.parse().unwrap(), NET)
}

/// Check K-5a of the roadmap: the first list has to be there within 5 seconds.
async fn list(hubs: Vec<HubClient>) -> Vec<Answer> {
    let start = Instant::now();
    let answers = gather(hubs, &Question::Servers(None), Duration::from_secs(4)).await;
    let time = start.elapsed();
    assert!(time < Duration::from_secs(5), "{time:?}");
    answers
}

fn count(answers: &[Answer]) -> usize {
    let entries: Vec<_> = answers
        .iter()
        .map(|answer| answer.entries.clone())
        .collect();
    merge(NET, &entries, system_clock()).servers.len()
}

#[tokio::test]
async fn hubs_that_stall_or_are_down_do_not_hold_up_the_list() {
    let (a, b) = (TestHub::start().await, TestHub::start().await);
    publish_many(&[&a, &b]).await;
    let silent = a.behind_stalls(0, usize::MAX).await;
    let stalled = a.behind_stalls(16 * 1024, usize::MAX).await;
    let answers = list(vec![silent, stalled, closed().await, b.client()]).await;
    assert_eq!(count(&answers), usize::from(MANY));
    assert!(matches!(answers[0].outcome, Outcome::Unfinished));
    assert!(!matches!(answers[1].outcome, Outcome::Complete));
    assert!(matches!(answers[2].outcome, Outcome::Failed(_)));
    assert!(matches!(answers[3].outcome, Outcome::Complete));
}

#[tokio::test]
async fn a_part_of_the_list_is_better_than_nothing() {
    let hub = TestHub::start().await;
    publish_many(&[&hub]).await;
    let stalled = hub.behind_stalls(30 * 1024, usize::MAX).await;
    let answers = list(vec![stalled]).await;
    assert!((1..usize::from(MANY)).contains(&count(&answers)));
    assert!(matches!(answers[0].outcome, Outcome::Unfinished));
}

#[tokio::test]
async fn a_stalled_answer_is_continued_over_a_new_connection() {
    let hub = TestHub::start().await;
    publish_many(&[&hub]).await;
    // The first connection is only for the proof of identity.
    let stalled = hub.behind_stalls(30 * 1024, 2).await;
    let answers = list(vec![stalled]).await;
    assert_eq!(count(&answers), usize::from(MANY));
    assert!(matches!(answers[0].outcome, Outcome::Complete));
}
