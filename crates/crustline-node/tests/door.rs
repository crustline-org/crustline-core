//! Players who enter an unchanged game server through the door of its node.

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crustline_client::door::{Passage, open};
use crustline_client::join::{Joined, Target, join};
use crustline_core::announcement::{Endpoint as Address, Kind, Purpose, Transport};
use crustline_core::phrase::Entropy;
use crustline_core::record::Network;
use crustline_net::identity::LocalIdentity;
use crustline_net::system_clock;
use crustline_node::accounts::Accounts;
use crustline_node::door::Door;
use crustline_node::endpoint::Endpoint;
use tempfile::TempDir;
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;

const NET: Network = Network(*b"nodetest");
const PATIENCE: Duration = Duration::from_secs(5);
/// Long enough for a packet that would come.
const MOMENT: Duration = Duration::from_millis(200);

/// A game that knows nothing of Crustline.
struct Game(UdpSocket);

impl Game {
    async fn start() -> Self {
        Self(UdpSocket::bind("127.0.0.1:0").await.unwrap())
    }

    async fn receive(&self) -> (Vec<u8>, SocketAddr) {
        timeout(PATIENCE, receive(&self.0)).await.unwrap()
    }

    async fn hears_nothing(&self) -> bool {
        timeout(MOMENT, receive(&self.0)).await.is_err()
    }
}

async fn receive(socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    let mut buffer = vec![0; 1 << 16];
    loop {
        match socket.recv_from(&mut buffer).await {
            Ok((length, from)) => return (buffer[..length].into(), from),
            // Windows reports here that an earlier packet has found nobody.
            Err(error) if error.kind() == ErrorKind::ConnectionReset => {}
            Err(error) => panic!("{error}"),
        }
    }
}

struct Node {
    endpoint: Arc<Endpoint>,
    sign_in: u16,
    door: SocketAddr,
    stop: oneshot::Sender<()>,
    running: JoinHandle<()>,
}

impl Node {
    async fn start(dir: &Path, game: &Game, listen: SocketAddr) -> Self {
        let path = dir.join("server.identity");
        if !path.exists() {
            let entropy = Entropy::new([1; 32]);
            LocalIdentity::create(&path, NET, &entropy, system_clock()).unwrap();
        }
        let identity = LocalIdentity::open(&path).unwrap();
        let mut accounts = Accounts::open(&dir.join("accounts.db")).unwrap();
        let (start, admitted) = accounts.start_door(system_clock()).unwrap();
        let endpoint = Endpoint::new(&identity, accounts, system_clock).unwrap();
        let target = game.0.local_addr().unwrap();
        let door = Arc::new(Door::open(listen, None, target, start, admitted).unwrap());
        endpoint.open_door(&door);
        let door_port = door.port();
        let (stop, stopped) = oneshot::channel::<()>();
        let running = tokio::spawn(door.run(|_| {}, async { drop(stopped.await) }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sign_in = listener.local_addr().unwrap().port();
        tokio::spawn(endpoint.clone().serve(listener, std::future::pending()));
        Self {
            endpoint,
            sign_in,
            door: ([127, 0, 0, 1], door_port).into(),
            stop,
            running,
        }
    }

    async fn stop(self) {
        drop(self.stop);
        self.running.await.unwrap();
    }

    async fn join(&self, player: u8) -> Joined {
        let address = Address {
            kind: Kind::Direct,
            purpose: Purpose::Node,
            transport: Transport::Tcp,
            host: "127.0.0.1".into(),
            port: self.sign_in,
            priority: 0,
        };
        let target = Target {
            network: NET,
            server: self.endpoint.server(),
            identity: &[],
        };
        let allowed = ["127.0.0.0/8".parse().unwrap()];
        let secret = Entropy::new([player; 32]);
        let now = system_clock();
        join(&target, &[address], &allowed, &secret, now, None)
            .await
            .unwrap()
    }

    /// Signs a player in and opens the way.
    async fn enter(&self, player: u8) -> (Joined, Passage) {
        let mut joined = self.join(player).await;
        let passage = open(joined.door.take().unwrap()).await.unwrap();
        (joined, passage)
    }
}

/// The game on the computer of a player.
async fn client(passage: &Passage) -> UdpSocket {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    socket.connect(passage.address()).await.unwrap();
    socket
}

fn any() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

async fn world() -> (TempDir, Game, Node) {
    let dir = tempfile::tempdir().unwrap();
    let game = Game::start().await;
    let node = Node::start(dir.path(), &game, any()).await;
    (dir, game, node)
}

#[tokio::test]
async fn packets_travel_both_ways() {
    let (_dir, game, node) = world().await;
    let (joined, passage) = node.enter(1).await;
    let (other, other_passage) = node.enter(2).await;
    let (one, two) = (client(&passage).await, client(&other_passage).await);
    // Also an empty one and one that is as long as a packet can be on most ways.
    for length in [5, 0, 1200, 1441] {
        let packet = vec![length as u8; length];
        one.send(&packet).await.unwrap();
        let (arrived, from) = game.receive().await;
        assert_eq!(arrived, packet);
        game.0.send_to(&packet, from).await.unwrap();
        let (answer, _) = timeout(PATIENCE, receive(&one)).await.unwrap();
        assert_eq!(answer, packet);
    }
    one.send(b"one").await.unwrap();
    let (_, first) = game.receive().await;
    two.send(b"two").await.unwrap();
    let (_, second) = game.receive().await;
    assert!(first.ip().is_loopback() && second.ip().is_loopback());
    // Linux and Windows have an address for each player.
    if cfg!(any(target_os = "linux", windows)) {
        assert_ne!(first.ip(), second.ip());
        let visitors = node.endpoint.door().unwrap().visitors();
        let find = |player| visitors.iter().find(|visitor| visitor.player == player);
        assert_eq!(find(joined.player).unwrap().address, first.ip());
        assert_eq!(find(other.player).unwrap().address, second.ip());
    }
}

#[tokio::test]
async fn nobody_passes_without_a_sign_in() {
    let (_dir, game, node) = world().await;
    let (_, passage) = node.enter(1).await;
    let stranger = UdpSocket::bind(any()).await.unwrap();
    for length in [0, 1, 31, 1200] {
        let packet = vec![1; length];
        stranger.send_to(&packet, node.door).await.unwrap();
    }
    assert!(game.hears_nothing().await);
    assert!(timeout(MOMENT, receive(&stranger)).await.is_err());
    // It does not matter to those who have signed in.
    client(&passage).await.send(b"hello").await.unwrap();
    assert_eq!(game.receive().await.0, b"hello");
}

#[tokio::test]
async fn a_ban_ends_the_visit_after_the_last_words_of_the_game() {
    let (dir, game, node) = world().await;
    let (joined, passage) = node.enter(1).await;
    let (_, other) = node.enter(2).await;
    let (banned, present) = (client(&passage).await, client(&other).await);
    banned.send(b"hello").await.unwrap();
    let (_, from) = game.receive().await;
    let now = system_clock();
    assert!(
        node.endpoint
            .ban(&joined.player, "Cheating", None, now)
            .unwrap()
    );
    // The game hears nothing more, but can say why it removes the player.
    banned.send(b"still here").await.unwrap();
    assert!(game.hears_nothing().await);
    game.0.send_to(b"You are banned", from).await.unwrap();
    let (reason, _) = timeout(PATIENCE, receive(&banned)).await.unwrap();
    assert_eq!(reason, b"You are banned");
    timeout(PATIENCE, passage.closed()).await.unwrap();
    banned.send(b"still here").await.unwrap();
    assert!(game.hears_nothing().await);
    game.0.send_to(b"answer", from).await.unwrap();
    assert!(timeout(MOMENT, receive(&banned)).await.is_err());
    present.send(b"hello").await.unwrap();
    assert_eq!(game.receive().await.0, b"hello");
    // Not even the next start of the node lets the player in again.
    let door = node.door;
    node.stop().await;
    let _node = Node::start(dir.path(), &game, door).await;
    banned.send(b"still here").await.unwrap();
    assert!(game.hears_nothing().await);
}

#[tokio::test]
async fn the_game_does_not_notice_a_restart_of_the_node() {
    let (dir, game, node) = world().await;
    let (_, passage) = node.enter(1).await;
    let player = client(&passage).await;
    player.send(b"before").await.unwrap();
    let (_, before) = game.receive().await;
    let door = node.door;
    node.stop().await;
    player.send(b"lost").await.unwrap();
    assert!(game.hears_nothing().await);
    let _node = Node::start(dir.path(), &game, door).await;
    player.send(b"after").await.unwrap();
    let (arrived, after) = game.receive().await;
    assert_eq!(arrived, b"after");
    if cfg!(any(target_os = "linux", windows)) {
        assert_eq!(after, before);
    }
    game.0.send_to(b"answer", after).await.unwrap();
    let (answer, _) = timeout(PATIENCE, receive(&player)).await.unwrap();
    assert_eq!(answer, b"answer");
}

#[tokio::test]
async fn only_the_game_uses_the_way_until_it_is_silent() {
    let (_dir, game, node) = world().await;
    let (_, passage) = node.enter(1).await;
    let (first, second) = (client(&passage).await, client(&passage).await);
    first.send(b"first").await.unwrap();
    assert_eq!(game.receive().await.0, b"first");
    second.send(b"second").await.unwrap();
    assert!(game.hears_nothing().await);
    // The game tries again from another port.
    tokio::time::sleep(Duration::from_millis(2100)).await;
    second.send(b"second").await.unwrap();
    let (arrived, from) = game.receive().await;
    assert_eq!(arrived, b"second");
    game.0.send_to(b"answer", from).await.unwrap();
    let (answer, _) = timeout(PATIENCE, receive(&second)).await.unwrap();
    assert_eq!(answer, b"answer");
}

#[tokio::test]
async fn a_closed_port_is_explained() {
    let (_dir, _game, node) = world().await;
    let door = node.join(1).await.door.unwrap();
    let port = door.address().port();
    node.stop().await;
    let error = open(door).await.err().unwrap().to_string();
    assert!(error.contains(&format!("UDP 127.0.0.1:{port}")), "{error}");
}
