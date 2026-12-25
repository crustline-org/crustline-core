//! The side of the node: keeps a tunnel to a relay and passes on to the game
//! what comes out of it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use crustline_core::record::{Network, SubjectId};
use crustline_core::tunnel::Arrival;
use crustline_net::files;
use crustline_net::identity::LocalIdentity;
use ed25519_dalek::SigningKey;
use quinn::{Connection, Endpoint, RecvStream, SendStream, VarInt};
use sha2::{Digest, Sha256};
use tokio::net::{TcpSocket, TcpStream, UdpSocket, lookup_host};
use tokio::sync::watch;
use tokio::task::{AbortHandle, JoinSet};

use crate::address::RelayAddress;
use crate::carry::carry;
use crate::flows::SILENCE;
use crate::lock;
use crate::quic::{Packets, ask, binding, dial, keep_pace};
pub use crate::wire::Ports;
use crate::wire::{
    Door, Grant, MAX_MESSAGE, MAX_PACKET, Request, pack, read_short, read_visitor, split_address,
    write_short,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Between two attempts to reach the relay: at first, and at most.
const RETRY: Duration = Duration::from_secs(1);
const MAX_RETRY: Duration = Duration::from_secs(30);
/// Between the ends of the two connections of a tunnel.
const CLOSING: Duration = Duration::from_secs(1);
const CLEANING: Duration = Duration::from_secs(10);

thread_local! {
    /// One for all players, because each of them has its own socket.
    static BUFFER: RefCell<Vec<u8>> = RefCell::new(vec![0; MAX_PACKET]);
}

/// How the node proves to a relay which server it belongs to.
pub struct Credentials {
    network: Network,
    server: SubjectId,
    key: SigningKey,
    records: Vec<Vec<u8>>,
}

impl Credentials {
    pub fn new(identity: &LocalIdentity) -> Self {
        Self {
            network: identity.network(),
            server: identity.id(),
            key: identity.key().clone(),
            records: identity.records().map(|record| record.wire().into()).into(),
        }
    }
}

/// Where the node passes on what comes from players.
#[derive(Clone, Copy, Debug)]
pub struct Targets {
    /// TCP.
    pub sign_in: SocketAddr,
    /// UDP and TCP.
    pub game: SocketAddr,
}

/// The state of a tunnel.
#[derive(Clone)]
pub enum State {
    /// The first attempt has not ended yet.
    Opening,
    Open(Link),
    /// It is tried again. The reason is for people.
    Failed(String),
}

/// An open tunnel.
#[derive(Clone)]
pub struct Link {
    control: Connection,
    ports: Ports,
}

impl Link {
    /// The public ports at the relay.
    pub fn ports(&self) -> Ports {
        self.ports
    }

    /// How long a message to the relay and back takes.
    pub fn round_trip(&self) -> Duration {
        self.control.rtt()
    }

    /// Connects `stream` to a Hub, which sees only the address of the relay.
    pub async fn reach_hub(&self, host: &str, port: u16, stream: TcpStream) -> Result<()> {
        let (mut send, mut receive) = self.control.open_bi().await?;
        write_short(&mut send, format!("{host} {port}").as_bytes()).await?;
        let refusal = read_short(&mut receive).await?;
        ensure!(
            refusal.is_empty(),
            "the relay does not reach the Hub: {}",
            String::from_utf8_lossy(&refusal).escape_debug()
        );
        // What goes wrong later concerns only the two ends.
        let _ = carry(stream, send, receive).await;
        Ok(())
    }
}

/// Keeps a tunnel to the relay and opens it again whenever it fails.
pub async fn keep(
    relay: RelayAddress,
    credentials: Arc<Credentials>,
    targets: Targets,
    wish: Ports,
    states: watch::Sender<State>,
) {
    files::allow_many();
    let mut wish = wish;
    let mut pause = RETRY;
    loop {
        let reason = match open(&relay, &credentials, wish).await {
            Ok(tunnel) => {
                // Even if somebody else has got them in the meantime.
                wish = tunnel.link.ports;
                states.send_replace(State::Open(tunnel.link.clone()));
                let start = Instant::now();
                let reason = tunnel.run(targets).await;
                // Otherwise two nodes of one server would push each other out
                // without a pause.
                if start.elapsed() > MAX_RETRY {
                    pause = RETRY;
                }
                reason
            }
            Err(error) => format!("{error:#}"),
        };
        states.send_replace(State::Failed(reason));
        tokio::time::sleep(pause).await;
        pause = (2 * pause).min(MAX_RETRY);
    }
}

struct Tunnel {
    endpoint: Endpoint,
    game: Connection,
    link: Link,
}

async fn open(relay: &RelayAddress, credentials: &Credentials, wish: Ports) -> Result<Tunnel> {
    let resolve = lookup_host((relay.host.as_str(), relay.port));
    let addresses = tokio::time::timeout(CONNECT_TIMEOUT, resolve)
        .await
        .context("the name of the relay is not found in time")??;
    let mut result = Err(anyhow::anyhow!("the name of the relay has no address"));
    for address in addresses.take(4) {
        let open = open_at(address, relay, credentials, wish);
        result = match tokio::time::timeout(CONNECT_TIMEOUT, open).await {
            Ok(result) => result,
            Err(_) => Err(anyhow::anyhow!("the relay does not answer in time")),
        };
        if result.is_ok() {
            break;
        }
    }
    result
}

async fn open_at(
    address: SocketAddr,
    relay: &RelayAddress,
    credentials: &Credentials,
    wish: Ports,
) -> Result<Tunnel> {
    let endpoint = dial(address, relay.id)?;
    // The certificate has no useful name, and the relay ignores this one.
    let connect = || endpoint.connect(address, "crustline.invalid");
    let control = connect()?.await?;
    let arrival = Arrival {
        network: credentials.network,
        server: credentials.server,
        binding: binding(&control)?,
    };
    let join = Request::Join {
        records: credentials.records.clone(),
        signature: arrival.sign(&credentials.key),
        wish,
    };
    let grant = Grant::decode(&ask(&control, &join.encode(), MAX_MESSAGE).await?)?;
    let game = connect()?.await?;
    let request = Request::Game {
        ticket: grant.ticket,
    };
    ask(&game, &request.encode(), MAX_MESSAGE).await?;
    keep_pace(&game);
    let ports = grant.ports;
    Ok(Tunnel {
        endpoint,
        game,
        link: Link { control, ports },
    })
}

impl Tunnel {
    /// Passes everything on until the tunnel ends, and returns why.
    async fn run(self, targets: Targets) -> String {
        let control = self.link.control.clone();
        let game = Arc::new(Game {
            packets: Packets::new(self.game.clone()),
            address: targets.game,
            players: Mutex::default(),
        });
        // Ends all of them when this function is left.
        let mut tasks = JoinSet::new();
        tasks.spawn(game.clone().receive());
        tasks.spawn(game.clone().receive_large());
        tasks.spawn(async move {
            loop {
                tokio::time::sleep(CLEANING).await;
                game.forget_silent(Instant::now());
            }
        });
        tasks.spawn(accept(control.clone(), targets));
        let reason = tokio::select! {
            reason = control.closed() => reason,
            // The relay closes the other one as well, and says why.
            reason = self.game.closed() => {
                let why = tokio::time::timeout(CLOSING, control.closed()).await;
                why.unwrap_or(reason)
            }
        };
        self.endpoint.close(VarInt::from_u32(0), b"");
        format!("the tunnel has ended: {reason}")
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.endpoint.close(VarInt::from_u32(0), b"");
    }
}

/// The packets between the tunnel and the game.
struct Game {
    packets: Packets,
    address: SocketAddr,
    players: Mutex<HashMap<SocketAddr, Player>>,
}

/// The game sees each player as a program on this machine.
struct Player {
    socket: Arc<UdpSocket>,
    answers: AbortHandle,
    last: Instant,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.answers.abort();
    }
}

impl Game {
    async fn receive(self: Arc<Self>) {
        while let Ok(packet) = self.packets.receive().await {
            self.deliver(packet).await;
        }
    }

    async fn receive_large(self: Arc<Self>) {
        let mut reading = JoinSet::new();
        while let Ok(packet) = self.packets.accept_large().await {
            while reading.try_join_next().is_some() {}
            let game = self.clone();
            reading.spawn(async move {
                if let Some(packet) = packet.read().await {
                    game.deliver(packet).await;
                }
            });
        }
    }

    async fn deliver(&self, packet: Bytes) {
        let Some((packet, player)) = split_address(packet) else {
            return;
        };
        match self.socket_of(player) {
            // Fails while the game does not run.
            Ok(socket) => drop(socket.send(&packet).await),
            Err(error) => eprintln!("cannot pass a player on to the game: {error}"),
        }
    }

    fn socket_of(&self, player: SocketAddr) -> io::Result<Arc<UdpSocket>> {
        let mut players = lock(&self.players);
        let now = Instant::now();
        if let Some(known) = players.get_mut(&player) {
            known.last = now;
            return Ok(known.socket.clone());
        }
        let socket = Arc::new(connect_udp(self.address, player.ip())?);
        let answers = answer(socket.clone(), player, self.packets.clone());
        let known = Player {
            socket: socket.clone(),
            answers: tokio::spawn(answers).abort_handle(),
            last: now,
        };
        players.insert(player, known);
        Ok(socket)
    }

    fn forget_silent(&self, now: Instant) {
        let is_present = |player: &Player| now.saturating_duration_since(player.last) <= SILENCE;
        lock(&self.players).retain(|_, player| is_present(player));
    }
}

/// Sends what the game answers to one player.
async fn answer(socket: Arc<UdpSocket>, player: SocketAddr, packets: Packets) {
    loop {
        if socket.readable().await.is_err() {
            return;
        }
        let packet = BUFFER.with_borrow_mut(|buffer| {
            let length = socket.try_recv(buffer)?;
            Ok::<_, io::Error>(pack(&buffer[..length], player))
        });
        match packet {
            Ok(packet) => packets.send(packet),
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            // The game does not run. The player may still be there when it does.
            Err(_) => tokio::task::yield_now().await,
        }
    }
}

/// An address within this machine for each address of a player.
///
/// Many games limit or ban addresses. If all players came from the same one,
/// they would share these limits.
fn stand_in(player: IpAddr) -> Ipv4Addr {
    let hash = match player {
        IpAddr::V4(ip) => Sha256::digest(ip.octets()),
        IpAddr::V6(ip) => Sha256::digest(ip.octets()),
    };
    // Never 127.0.0.1, which games may trust.
    Ipv4Addr::new(127, 64 | hash[0], hash[1], hash[2].clamp(1, 254))
}

/// Where a connection for this player comes from. Not every system has more
/// than one local address.
fn sources(target: SocketAddr, player: IpAddr) -> Vec<SocketAddr> {
    let any: SocketAddr = match target {
        SocketAddr::V4(_) => ([0, 0, 0, 0], 0).into(),
        SocketAddr::V6(_) => ([0; 8], 0).into(),
    };
    let is_possible = target.is_ipv4() && target.ip().is_loopback();
    let own = is_possible.then(|| (stand_in(player), 0).into());
    own.into_iter().chain([any]).collect()
}

fn connect_udp(target: SocketAddr, player: IpAddr) -> io::Result<UdpSocket> {
    let bind = std::net::UdpSocket::bind(&sources(target, player)[..])?;
    bind.set_nonblocking(true)?;
    bind.connect(target)?;
    UdpSocket::from_std(bind)
}

async fn connect_tcp(target: SocketAddr, player: IpAddr) -> io::Result<TcpStream> {
    let socket = match target {
        SocketAddr::V4(_) => TcpSocket::new_v4()?,
        SocketAddr::V6(_) => TcpSocket::new_v6()?,
    };
    // The first one is enough, because the system chooses one by itself.
    if let Some(source) = sources(target, player).first() {
        let _ = socket.bind(*source);
    }
    socket.connect(target).await
}

/// Accepts the TCP connections of players.
async fn accept(control: Connection, targets: Targets) {
    let mut visitors = JoinSet::new();
    while let Ok((send, receive)) = control.accept_bi().await {
        while visitors.try_join_next().is_some() {}
        // What goes wrong here concerns only this player.
        visitors.spawn(async move { drop(let_in(send, receive, targets).await) });
    }
}

async fn let_in(mut send: SendStream, mut receive: RecvStream, targets: Targets) -> Result<()> {
    let (door, player) = read_visitor(&mut receive).await?;
    let target = match door {
        Door::SignIn => targets.sign_in,
        Door::Game => targets.game,
    };
    match connect_tcp(target, player.ip()).await {
        Ok(stream) => carry(stream, send, receive).await,
        Err(error) => {
            let _ = send.reset(VarInt::from_u32(1));
            Err(error.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_player_has_an_address_within_the_machine() {
        let of = |text: &str| stand_in(text.parse().unwrap());
        for player in ["192.0.2.7", "2001:db8::1"] {
            assert_eq!(of(player), of(player));
            assert!(of(player).is_loopback());
            assert!(of(player).octets()[1] >= 64);
        }
        assert_ne!(of("192.0.2.7"), of("192.0.2.8"));
    }
}
