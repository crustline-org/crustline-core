//! A node, two independent Hubs and a client, connected over HTTP.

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
use crustline_core::record::Network;
use crustline_hub::http::{Hub, router};
use crustline_hub::store::Store;
use crustline_net::hello;
use crustline_net::hub::HubAddress;
use crustline_net::identity::LocalIdentity;
use crustline_net::server::{Limits, serve};
use crustline_net::system_clock;
use crustline_net::tls::Certificate;
use crustline_node::hub_state::HubBoard;
use crustline_node::publisher::{Schedule, run};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt, copy};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

const NET: Network = Network(*b"nodetest");
const PATIENCE: Duration = Duration::from_secs(10);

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

    fn announcing(
        mut identity: LocalIdentity,
        announcement: Announcement,
        hubs: &[&TestHub],
    ) -> Self {
        let (stop, stopped) = oneshot::channel();
        let hubs: Vec<_> = hubs.iter().map(|hub| hub.client()).collect();
        let schedule = Schedule {
            renewal: Duration::from_secs(300),
            retry: Duration::from_millis(50),
            farewell: Duration::from_secs(1),
        };
        let task = tokio::spawn(async move {
            let stopped = async { drop(stopped.await) };
            let addresses = hubs.iter().map(|hub| hub.address().to_string());
            let board = Arc::new(HubBoard::new(addresses));
            run(
                &mut identity,
                &announcement,
                hubs,
                &board,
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
        let id = self.client.id().await.unwrap();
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
