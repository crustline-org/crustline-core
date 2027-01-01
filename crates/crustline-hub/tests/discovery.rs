//! Hubs that know only one other Hub and find the rest.

mod common;

use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

use common::Server;
use crustline_core::cbor;
use crustline_core::hub_announcement::{HubAnnouncement, HubEndpoint, SYNC};
use crustline_core::identity::{ANNOUNCE, NewDelegation, RootKeys};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Draft, Record, Signer, SubjectId};
use crustline_core::signature::PublicKey;
use crustline_hub::client::HttpPeer;
use crustline_hub::service::{self, Options};
use crustline_net::hub::{HubAddress, HubConnector};
use crustline_net::identity::LocalIdentity;
use crustline_net::system_clock;
use ed25519_dalek::SigningKey;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

const NET: crustline_core::record::Network = common::NET;
const INTERVAL: Duration = Duration::from_millis(100);

/// The place of one Hub, which keeps its files and its port when it restarts.
struct Place {
    dir: TempDir,
    port: u16,
    id: SubjectId,
}

struct Running {
    stop: oneshot::Sender<()>,
    task: JoinHandle<anyhow::Result<()>>,
}

/// A port that stays free until its Hub starts. The system would choose one from
/// the range that it also uses for outgoing connections, and could take it back.
fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(20_000);
    loop {
        let port = NEXT.fetch_add(1, Ordering::Relaxed);
        if std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
            return port;
        }
    }
}

impl Place {
    fn new(phrase: u8) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let entropy = Entropy::new([phrase; 32]);
        let path = dir.path().join("hub.identity");
        let identity = LocalIdentity::create(&path, NET, &entropy, system_clock()).unwrap();
        Self {
            dir,
            port: free_port(),
            id: identity.id(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        Path::new(self.dir.path()).join(name)
    }

    fn address(&self) -> HubAddress {
        let address = HubAddress::from_parts("127.0.0.1", self.port).unwrap();
        address.with_id(self.id)
    }

    fn options(&self, peers: &[&Place]) -> Options {
        Options {
            identity: self.path("hub.identity"),
            database: self.path("hub.db"),
            listen: SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)),
            plain_http: false,
            peers: peers.iter().map(|peer| peer.address()).collect(),
            neighbours: 4,
            public_address: Some(self.address()),
            allowed_networks: vec!["127.0.0.0/8".parse().unwrap()],
            games: Vec::new(),
            sync_interval: INTERVAL,
            mirrors: Vec::new(),
            approved_keys: Vec::new(),
            outside: Vec::new(),
            mirror_data: self.path("mirror"),
        }
    }

    async fn start(&self, peers: &[&Place]) -> Running {
        start(self.options(peers)).await
    }

    fn client(&self) -> HttpPeer {
        HttpPeer::new(self.address(), NET)
    }

    async fn has(&self, server: &Server) -> anyhow::Result<bool> {
        let connector = HubConnector::new(self.address(), NET);
        let path = format!("id/{}", hex::encode(server.id().0));
        Ok(connector.get(&path, &[]).await?.is_some())
    }

    /// Whom this Hub tells others about.
    async fn lists(&self) -> anyhow::Result<Vec<SubjectId>> {
        let hubs = self.client().hubs().await?;
        let id = |records: &Vec<Vec<u8>>| Record::parse(&records[2]).unwrap().subject_id();
        Ok(hubs.iter().map(id).collect())
    }
}

async fn start(options: Options) -> Running {
    let (stop, stopped) = oneshot::channel();
    let stopped = async { drop(stopped.await) };
    let task = service::start(options, stopped).await.unwrap();
    Running { stop, task }
}

impl Running {
    async fn stop(self) {
        drop(self.stop);
        self.task.await.unwrap().unwrap();
    }
}

/// Publishes the identity of a new server and returns the server.
async fn publish(place: &Place, seed: u8) -> Server {
    let mut server = Server::new(seed);
    server.generation = system_clock() / 1000 - 60;
    let records = [server.inception(), server.delegation()];
    let wires = records.iter().map(|record| record.wire().to_vec());
    place.client().publish(wires.collect()).await.unwrap();
    server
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

/// The first Hub knows nobody, the others know only the first one. When it is
/// gone, the others still exchange records with each other.
#[tokio::test]
async fn hubs_find_each_other_through_a_common_neighbour() {
    let places = [1, 2, 3].map(Place::new);
    let [a, b, c] = &places;
    let first = a.start(&[]).await;
    let _b = b.start(&[a]).await;
    let c_running = c.start(&[a]).await;
    for place in &places {
        eventually("every Hub has seen every other one", async || {
            let listed = place.lists().await?;
            Ok(places.iter().all(|place| listed.contains(&place.id)))
        })
        .await;
    }
    let server = publish(c, 11).await;
    eventually("the first Hub reads the others too", async || {
        a.has(&server).await
    })
    .await;

    first.stop().await;
    let server = publish(b, 12).await;
    eventually("c reads b", async || c.has(&server).await).await;

    // The address book is enough to come back without any configuration.
    c_running.stop().await;
    let server = publish(b, 13).await;
    let _c = c.start(&[]).await;
    eventually("c finds b again", async || c.has(&server).await).await;
}

/// Signs an announcement for an identity that has no Hub.
fn invented(phrase: u8, port: u16) -> (SubjectId, Vec<Vec<u8>>) {
    let now = system_clock();
    let generation = now / 1000 - 60;
    let root = RootKeys::derive(&Entropy::new([phrase; 32]), 0);
    let key = SigningKey::from_bytes(&[phrase; 32]);
    let delegation = NewDelegation {
        slot: "node".into(),
        generation,
        key: Some(PublicKey::ed25519(&key.verifying_key())),
        caps: vec![ANNOUNCE.into()],
        not_before: generation,
        not_after: generation + 86_400,
    };
    let inception = root.inception(NET);
    let id = inception.subject_id();
    let announcement = HubAnnouncement {
        endpoints: vec![HubEndpoint {
            host: "127.0.0.1".into(),
            port,
        }],
        capabilities: vec![SYNC.into()],
        games: None,
    };
    let draft = Draft {
        network: NET,
        kind: crustline_core::hub_announcement::KIND.into(),
        subject: id,
        tag: Vec::new(),
        ts: now,
        expires: now + 3_600_000,
        deleted: false,
        signer: Signer::Slot {
            slot: "node".into(),
            generation,
        },
        must: Vec::new(),
        body: announcement.to_body(),
    };
    let records = [
        inception,
        root.delegate(NET, now, &delegation).unwrap(),
        draft.sign(&key).unwrap(),
    ];
    (
        id,
        records.iter().map(|record| record.wire().into()).collect(),
    )
}

/// An announcement with the address of somebody else makes nobody believe that
/// its author is there, and does not keep the real Hub from being found.
#[tokio::test]
async fn a_false_address_is_not_passed_on() {
    let [a, b] = [1, 2].map(Place::new);
    let _a = a.start(&[]).await;
    let (impostor, records) = invented(9, b.port);
    a.client().publish(records).await.unwrap();
    let _b = b.start(&[]).await;
    let server = publish(&b, 11).await;
    eventually("a finds b at the address", async || a.has(&server).await).await;
    assert!(!a.lists().await.unwrap().contains(&impostor));
}

/// By default a stranger cannot make a Hub connect to its local network.
#[tokio::test]
async fn local_addresses_are_not_visited() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let a = Place::new(1);
    let mut options = a.options(&[]);
    options.allowed_networks.clear();
    let running = start(options).await;
    let (_, records) = invented(9, port);
    a.client().publish(records).await.unwrap();
    let wait = tokio::time::timeout(10 * INTERVAL, listener.accept());
    assert!(wait.await.is_err(), "somebody has connected");
    running.stop().await;

    // The same with permission, to be sure that the test would notice.
    let _a = a.start(&[]).await;
    let wait = tokio::time::timeout(100 * INTERVAL, listener.accept());
    assert!(wait.await.is_ok(), "nobody has connected");
}

#[tokio::test]
async fn hubs_for_different_games_do_not_read_each_other() {
    let [all, chess, go] = [1, 2, 3].map(Place::new);
    let _all = all.start(&[]).await;
    let mut running = Vec::new();
    for (place, game) in [(&chess, "chess"), (&go, "go")] {
        let mut options = place.options(&[&all]);
        options.games = vec![game.into()];
        running.push(start(options).await);
    }
    eventually("they have met", async || {
        Ok(chess.lists().await?.contains(&go.id) && go.lists().await?.contains(&chess.id))
    })
    .await;
    _all.stop().await;
    let server = publish(&go, 11).await;
    tokio::time::sleep(10 * INTERVAL).await;
    assert!(!chess.has(&server).await.unwrap());
}

/// Hubs that have enough neighbours still try others from time to time.
#[tokio::test]
async fn a_new_hub_is_read_although_all_places_are_taken() {
    let places = [1, 2, 3, 4].map(Place::new);
    let [a, b, c, new] = &places;
    let mut running = Vec::new();
    for (place, peers) in [(a, vec![]), (b, vec![a]), (c, vec![a, b])] {
        let mut options = place.options(&peers);
        options.neighbours = 2;
        running.push(start(options).await);
    }
    eventually("the places of a are taken", async || {
        let listed = a.lists().await?;
        Ok(listed.contains(&b.id) && listed.contains(&c.id))
    })
    .await;
    tokio::time::sleep(3 * INTERVAL).await;
    let mut options = new.options(&[a]);
    options.neighbours = 1;
    running.push(start(options).await);
    eventually("the new Hub is known", async || {
        Ok(a.lists().await?.contains(&new.id))
    })
    .await;
    let server = publish(new, 11).await;
    eventually("a reads the new Hub", async || a.has(&server).await).await;
}

/// A Hub that lost its database recovers with what its neighbours tell it.
#[tokio::test]
async fn a_lost_database_is_filled_again() {
    let [a, b, c] = [1, 2, 3].map(Place::new);
    let _a = a.start(&[]).await;
    let _b = b.start(&[&a]).await;
    let running = c.start(&[&a]).await;
    let server = publish(&b, 11).await;
    eventually("c has the server", async || c.has(&server).await).await;
    running.stop().await;
    std::fs::remove_file(c.path("hub.db")).unwrap();
    let _c = c.start(&[&a]).await;
    eventually("c has the server again", async || c.has(&server).await).await;
    eventually("the recovery has ended", async || {
        let connector = HubConnector::new(c.address(), NET);
        let info = connector.get("info", &[]).await?.unwrap();
        let cbor::Value::Map(fields) = cbor::decode(&info).unwrap() else {
            panic!("the answer is a map");
        };
        Ok(fields[3].1 == cbor::Value::text("ok"))
    })
    .await;
}
