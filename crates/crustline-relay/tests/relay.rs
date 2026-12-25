//! A relay and nodes on one machine, with real connections.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

use crustline_core::record::Network;
use crustline_net::identity::{LocalIdentity, new_entropy};
use crustline_net::system_clock;
use crustline_relay::address::RelayAddress;
use crustline_relay::relay::{Admission, Options, Relay};
use crustline_relay::tunnel::{Credentials, Link, Ports, State, Targets, keep};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::Instant;

const NET: Network = Network(*b"nodetest");
const PATIENCE: Duration = Duration::from_secs(20);
const NO_WISH: Ports = Ports {
    sign_in: 1,
    game: 1,
};

fn identity(directory: &Path) -> LocalIdentity {
    let path = directory.join("server.identity");
    LocalIdentity::create(&path, NET, &new_entropy().unwrap(), system_clock()).unwrap()
}

struct TestRelay {
    address: RelayAddress,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

/// Ports that no other test uses.
fn some_ports() -> RangeInclusive<u16> {
    static NEXT: AtomicU16 = AtomicU16::new(24_000);
    let first = NEXT.fetch_add(10, Ordering::Relaxed);
    first..=first + 9
}

impl TestRelay {
    fn start(
        directory: &TempDir,
        port: u16,
        ports: RangeInclusive<u16>,
        admission: Admission,
    ) -> Self {
        let relay = Relay::bind(Options {
            listen: (Ipv4Addr::LOCALHOST, port).into(),
            key: directory.path().join("relay.key"),
            ports,
            port_book: directory.path().join("ports.json"),
            admission,
            allowed_networks: vec!["127.0.0.0/8".parse().unwrap()],
        })
        .unwrap();
        let address = relay.local_addr().unwrap();
        let address = RelayAddress {
            host: address.ip().to_string(),
            port: address.port(),
            id: relay.id(),
        };
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(relay.run(async { drop(stopped.await) }));
        Self {
            address,
            stop,
            task,
        }
    }

    async fn stop(self) {
        self.stop.send(()).unwrap();
        self.task.await.unwrap();
        // The socket is closed in the background a moment later.
        let is_free = async {
            while UdpSocket::bind(local(self.address.port)).await.is_err() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(PATIENCE, is_free).await.unwrap();
    }
}

struct TestNode {
    states: watch::Receiver<State>,
    task: JoinHandle<()>,
}

impl TestNode {
    fn start(relay: &RelayAddress, identity: &LocalIdentity, targets: Targets) -> Self {
        let (sender, states) = watch::channel(State::Opening);
        let credentials = Arc::new(Credentials::new(identity));
        let task = tokio::spawn(keep(relay.clone(), credentials, targets, NO_WISH, sender));
        Self { states, task }
    }

    async fn wait<T>(&mut self, find: impl Fn(&State) -> Option<T>) -> T {
        let wait = async {
            loop {
                if let Some(found) = find(&self.states.borrow_and_update()) {
                    return found;
                }
                self.states.changed().await.unwrap();
            }
        };
        tokio::time::timeout(PATIENCE, wait).await.unwrap()
    }

    async fn link(&mut self) -> Link {
        self.wait(|state| match state {
            State::Open(link) => Some(link.clone()),
            _ => None,
        })
        .await
    }

    async fn failure(&mut self) -> String {
        self.wait(|state| match state {
            State::Failed(reason) => Some(reason.clone()),
            _ => None,
        })
        .await
    }
}

impl Drop for TestNode {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn local(port: u16) -> SocketAddr {
    (Ipv4Addr::LOCALHOST, port).into()
}

/// Returns every packet with the address of its sender in front, and every TCP
/// connection as it came.
async fn echo() -> Targets {
    let tcp = TcpListener::bind(local(0)).await.unwrap();
    let address = tcp.local_addr().unwrap();
    let udp = UdpSocket::bind(address).await.unwrap();
    tokio::spawn(async move {
        let mut buffer = vec![0; 65_535];
        loop {
            let (length, from) = udp.recv_from(&mut buffer).await.unwrap();
            let IpAddr::V4(ip) = from.ip() else {
                unreachable!();
            };
            let answer = [&ip.octets(), &buffer[..length]].concat();
            udp.send_to(&answer, from).await.unwrap();
        }
    });
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = tcp.accept().await.unwrap();
            tokio::spawn(async move {
                let (mut read, mut write) = stream.split();
                let _ = tokio::io::copy(&mut read, &mut write).await;
                let _ = write.shutdown().await;
            });
        }
    });
    Targets {
        sign_in: address,
        game: address,
    }
}

async fn receive(socket: &UdpSocket) -> (Ipv4Addr, Vec<u8>) {
    let mut buffer = vec![0; 65_535];
    let length = tokio::time::timeout(PATIENCE, socket.recv(&mut buffer));
    let length = length.await.unwrap().unwrap();
    let ip: [u8; 4] = buffer[..4].try_into().unwrap();
    (ip.into(), buffer[4..length].to_vec())
}

async fn player(ip: Ipv4Addr, port: u16) -> UdpSocket {
    let socket = UdpSocket::bind((ip, 0)).await.unwrap();
    socket.connect(local(port)).await.unwrap();
    socket
}

#[tokio::test(flavor = "multi_thread")]
async fn packets_of_every_size_reach_the_game_and_return() {
    let directory = tempfile::tempdir().unwrap();
    let relay = TestRelay::start(&directory, 0, some_ports(), Admission::Everybody);
    let server = identity(directory.path());
    let mut node = TestNode::start(&relay.address, &server, echo().await);
    let port = node.link().await.ports().game;
    let first = player(Ipv4Addr::LOCALHOST, port).await;
    let mut seen = HashSet::new();
    for size in [0, 1, 100, 1200, 1400, 1472, 3000, 60_000] {
        let packet: Vec<_> = (0..size).map(|index| index as u8).collect();
        first.send(&packet).await.unwrap();
        let (ip, answer) = receive(&first).await;
        assert_eq!(answer, packet, "{size}");
        seen.insert(ip);
    }
    assert_eq!(seen.len(), 1, "one player keeps one address");

    // The game can tell players apart by their address. On systems with a single
    // local address it cannot.
    if cfg!(any(target_os = "linux", windows)) {
        let second = player(Ipv4Addr::new(127, 0, 0, 2), port).await;
        second.send(b"hello").await.unwrap();
        let (ip, _) = receive(&second).await;
        assert!(ip.is_loopback() && ip != Ipv4Addr::LOCALHOST);
        assert!(!seen.contains(&ip));
    }
}

/// A line to `target` that takes 20 ms each way and loses 2 % of the packets.
async fn bad_line(target: SocketAddr) -> u16 {
    let near = Arc::new(UdpSocket::bind(local(0)).await.unwrap());
    let far = Arc::new(UdpSocket::bind(local(0)).await.unwrap());
    far.connect(target).await.unwrap();
    let port = near.local_addr().unwrap().port();
    let (tell, node) = watch::channel(None);
    let lossy = |from: Arc<UdpSocket>, to: Arc<UdpSocket>, tell: Option<watch::Sender<_>>| {
        let node = node.clone();
        let (sender, mut waiting) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut buffer = vec![0; 65_535];
            let mut count = 0_u64;
            loop {
                count += 1;
                let (length, address) = from.recv_from(&mut buffer).await.unwrap();
                if let Some(tell) = &tell {
                    tell.send_replace(Some(address));
                }
                if !count.is_multiple_of(50) {
                    let due = Instant::now() + Duration::from_millis(20);
                    let _ = sender.send((due, buffer[..length].to_vec()));
                }
            }
        });
        tokio::spawn(async move {
            while let Some((due, packet)) = waiting.recv().await {
                tokio::time::sleep_until(due).await;
                let address = *node.borrow();
                let _ = match address {
                    Some(address) if to.peer_addr().is_err() => to.send_to(&packet, address).await,
                    _ => to.send(&packet).await,
                };
            }
        });
    };
    lossy(near.clone(), far.clone(), Some(tell));
    lossy(far, near, None);
    port
}

/// A connection that slows down after every loss, as downloads do, would lose
/// most of these packets.
#[tokio::test(flavor = "multi_thread")]
async fn a_bad_line_does_not_slow_down_the_game() {
    const PLAYERS: usize = 20;
    const PACKETS: usize = 800;
    let directory = tempfile::tempdir().unwrap();
    let relay = TestRelay::start(&directory, 0, some_ports(), Admission::Everybody);
    let server = identity(directory.path());
    let mut address = relay.address.clone();
    address.port = bad_line(local(address.port)).await;
    let mut node = TestNode::start(&address, &server, echo().await);
    let port = node.link().await.ports().game;
    let players: JoinSet<usize> = (0..PLAYERS)
        .map(|_| async move {
            let socket = player(Ipv4Addr::LOCALHOST, port).await;
            let send = async {
                let mut clock = tokio::time::interval(Duration::from_millis(5));
                for _ in 0..PACKETS {
                    clock.tick().await;
                    socket.send(&[0; 500]).await.unwrap();
                }
            };
            let receive = async {
                let mut buffer = [0; 600];
                let mut count = 0;
                let patience = Duration::from_secs(2);
                while let Ok(answer) =
                    tokio::time::timeout(patience, socket.recv(&mut buffer)).await
                {
                    answer.unwrap();
                    count += 1;
                }
                count
            };
            tokio::join!(send, receive).1
        })
        .collect();
    let received: usize = players.join_all().await.into_iter().sum();
    // The line itself takes 4 %.
    let share = received * 100 / (PLAYERS * PACKETS);
    assert!(share >= 90, "{share} % came back");
}

#[tokio::test(flavor = "multi_thread")]
async fn tcp_connections_reach_both_ports() {
    let directory = tempfile::tempdir().unwrap();
    let relay = TestRelay::start(&directory, 0, some_ports(), Admission::Everybody);
    let server = identity(directory.path());
    let mut node = TestNode::start(&relay.address, &server, echo().await);
    let ports = node.link().await.ports();
    assert_ne!(ports.sign_in, ports.game);
    for port in [ports.sign_in, ports.game] {
        let mut stream = TcpStream::connect(local(port)).await.unwrap();
        let sent: Vec<_> = (0..3_000_000_u32)
            .map(|index| (index % 251) as u8)
            .collect();
        let (mut read, mut write) = stream.split();
        let mut received = Vec::new();
        let exchange = async {
            tokio::join!(
                async {
                    write.write_all(&sent).await.unwrap();
                    write.shutdown().await.unwrap();
                },
                async { read.read_to_end(&mut received).await.unwrap() },
            )
        };
        tokio::time::timeout(PATIENCE, exchange).await.unwrap();
        assert!(received == sent);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_keeps_its_ports_when_the_relay_or_the_node_restarts() {
    let directory = tempfile::tempdir().unwrap();
    let ports = some_ports();
    let relay = TestRelay::start(&directory, 0, ports.clone(), Admission::Everybody);
    let address = relay.address.clone();
    let server = identity(directory.path());
    let targets = echo().await;
    let mut node = TestNode::start(&address, &server, targets);
    let before = node.link().await.ports();

    relay.stop().await;
    let reason = node.failure().await;
    assert!(reason.contains("the relay stops"), "{reason}");
    let relay = TestRelay::start(&directory, address.port, ports, Admission::Everybody);
    assert_eq!(relay.address, address, "the key is kept");
    assert_eq!(node.link().await.ports(), before);

    // The relay has not noticed yet that the first node is gone.
    let mut second = TestNode::start(&address, &server, targets);
    assert_eq!(second.link().await.ports(), before);
    let reason = node.failure().await;
    assert!(reason.contains("the server has come again"), "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_servers_on_the_list_are_admitted() {
    let directory = tempfile::tempdir().unwrap();
    let friend = identity(directory.path());
    let elsewhere = tempfile::tempdir().unwrap();
    let stranger = identity(elsewhere.path());
    let list = Admission::Servers(HashSet::from([friend.id()]));
    let relay = TestRelay::start(&directory, 0, some_ports(), list);
    let targets = echo().await;
    TestNode::start(&relay.address, &friend, targets)
        .link()
        .await;
    let reason = TestNode::start(&relay.address, &stranger, targets)
        .failure()
        .await;
    assert!(reason.contains("not on the list"), "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_node_tells_nothing_to_another_relay() {
    let directory = tempfile::tempdir().unwrap();
    let relay = TestRelay::start(&directory, 0, some_ports(), Admission::Everybody);
    let server = identity(directory.path());
    let mut other = relay.address.clone();
    other.id[0] ^= 1;
    let reason = TestNode::start(&other, &server, echo().await)
        .failure()
        .await;
    assert!(!reason.contains("refuses"), "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_relay_connects_only_to_hubs() {
    let directory = tempfile::tempdir().unwrap();
    let relay = TestRelay::start(&directory, 0, some_ports(), Admission::Everybody);
    let server = identity(directory.path());
    let targets = echo().await;
    let mut node = TestNode::start(&relay.address, &server, targets);
    let link = node.link().await;
    let listener = TcpListener::bind(local(0)).await.unwrap();
    let port = targets.game.port();
    for (host, port, expected) in [
        ("127.0.0.1", port, "no Hub proves its identity"),
        ("127.0.0.1", 25, "cannot have the port"),
        ("10.0.0.1", 8443, "not"),
        ("", 8443, "expected a host"),
    ] {
        let stream = TcpStream::connect(listener.local_addr().unwrap()).await;
        let error = link.reach_hub(host, port, stream.unwrap()).await;
        let error = error.unwrap_err().to_string();
        assert!(error.contains(expected), "{host}:{port}: {error}");
    }
}
