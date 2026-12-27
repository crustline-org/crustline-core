//! The way into a game server through its node.
//!
//! The game of the player connects to an address on this computer. What it sends
//! there travels sealed to the node, which passes it on to the game server.
//! Neither the game nor the game server has to know.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use anyhow::{Context, Result};
use crustline_net::datagrams::{Datagrams, MAX_PACKET, send_now};
use crustline_net::door::{Kind, Opener, Pass, Sealer, Side};
use tokio::net::UdpSocket;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::Instant;

/// For the first sign that the door can be reached.
const TIMEOUT: Duration = Duration::from_secs(5);
/// Between two questions until then.
const KNOCK: Duration = Duration::from_millis(250);
/// Routers forget a way that is not used, some after 30 seconds.
const ALIVE: Duration = Duration::from_secs(15);
/// Another local port may take over after the earlier one has been silent for
/// this long: a game may use a new one for each attempt to connect.
const TAKEOVER: Duration = Duration::from_secs(2);
const PAUSE: Duration = Duration::from_millis(5);

/// What the server has given to a player who may enter through its node. It is
/// good for one [`open`].
#[derive(PartialEq, Eq)]
pub struct Door {
    address: SocketAddr,
    pass: Pass,
}

impl fmt::Debug for Door {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut text = f.debug_struct("Door");
        text.field("address", &self.address).finish_non_exhaustive()
    }
}

impl Door {
    /// The door is at the address that has proven to be the node.
    pub(crate) fn new(node: IpAddr, pass: Pass) -> Self {
        Self {
            address: (node, pass.port).into(),
            pass,
        }
    }

    /// Where the door is (UDP).
    pub fn address(&self) -> SocketAddr {
        self.address
    }
}

/// Leads to the game server until it is dropped.
pub struct Passage {
    local: SocketAddr,
    closed: watch::Receiver<bool>,
    _tasks: JoinSet<()>,
}

/// Opens the way into the game. Fails if the door cannot be reached, for example
/// because a firewall in front of the server blocks its port.
pub async fn open(door: Door) -> Result<Passage> {
    let Door { address, pass } = door;
    let local = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let any: IpAddr = match address {
        SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let (is_reached, mut reached) = watch::channel(false);
    let (is_closed, closed) = watch::channel(false);
    let way = Arc::new(Way {
        local,
        remote: Datagrams::bind((any, 0).into())?,
        door: address,
        sealer: Sealer::new(&pass.key, Side::Player, pass.session, 0),
        game: Mutex::new(None),
    });
    let opener = Opener::new(&pass.key, Side::Node, pass.session);
    let mut tasks = JoinSet::new();
    tasks.spawn(way.clone().bring(opener, is_reached, is_closed));
    tasks.spawn(way.clone().take());
    tasks.spawn(way.clone().stay(reached.clone()));
    tokio::time::timeout(TIMEOUT, reached.wait_for(|reached| *reached))
        .await
        .with_context(|| {
            format!("the door of the server does not answer: is UDP {address} open there?")
        })??;
    Ok(Passage {
        local: way.local.local_addr()?,
        closed,
        _tasks: tasks,
    })
}

impl Passage {
    /// Where the game has to connect instead of the address of the server.
    pub fn address(&self) -> SocketAddr {
        self.local
    }

    /// Completes when the server has ended the visit, for example with a ban.
    /// It says nothing if the server just cannot be reached any more, because
    /// it may come back.
    pub async fn closed(&self) {
        let mut closed = self.closed.clone();
        if closed.wait_for(|closed| *closed).await.is_err() {
            std::future::pending().await
        }
    }
}

struct Way {
    /// For the game.
    local: UdpSocket,
    /// For the node.
    remote: Datagrams,
    door: SocketAddr,
    sealer: Sealer,
    /// Where the game is, and when it has last sent something.
    game: Mutex<Option<(SocketAddr, Instant)>>,
}

impl Way {
    /// From the game to the node.
    async fn take(self: Arc<Self>) {
        let mut buffer = vec![0; MAX_PACKET];
        let mut packet = Vec::new();
        loop {
            match self.local.recv_from(&mut buffer).await {
                Ok((length, from)) => {
                    if self.is_game(from, Instant::now()) {
                        self.send(Kind::Game, &buffer[..length], &mut packet);
                    }
                }
                // Windows reports here that the game has closed its port.
                Err(_) => tokio::time::sleep(PAUSE).await,
            }
        }
    }

    /// Other programs on this computer do not get in between.
    fn is_game(&self, from: SocketAddr, now: Instant) -> bool {
        let mut game = lock(&self.game);
        let is_game = game.is_none_or(|(known, last)| known == from || now - last >= TAKEOVER);
        if is_game {
            *game = Some((from, now));
        }
        is_game
    }

    /// From the node to the game.
    async fn bring(
        self: Arc<Self>,
        mut opener: Opener,
        reached: watch::Sender<bool>,
        closed: watch::Sender<bool>,
    ) {
        let receive = self.remote.receive(|_, sealed| {
            let Some(opened) = opener.open(sealed) else {
                return;
            };
            reached.send_if_modified(|reached| !std::mem::replace(reached, true));
            match opened.kind {
                Kind::Game => {
                    if let Some((game, _)) = *lock(&self.game) {
                        // The game may just have ended.
                        let _ = send_now(&self.local, opened.content, Some(game));
                    }
                }
                Kind::Alive => {}
                Kind::Closed => drop(closed.send_replace(true)),
            }
        });
        receive.await;
    }

    /// Keeps the way open while the game is silent.
    async fn stay(self: Arc<Self>, reached: watch::Receiver<bool>) {
        let mut packet = Vec::new();
        loop {
            self.send(Kind::Alive, b"", &mut packet);
            let pause = if *reached.borrow() { ALIVE } else { KNOCK };
            tokio::time::sleep(pause).await;
        }
    }

    fn send(&self, kind: Kind, content: &[u8], packet: &mut Vec<u8>) {
        self.sealer.seal(kind, content, packet);
        self.remote.send(self.door.into(), packet);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}
