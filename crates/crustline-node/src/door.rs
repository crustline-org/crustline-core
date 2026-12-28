//! The door: a UDP port through which players who have signed in reach a game
//! server that knows nothing of Crustline.
//!
//! The packets of the game travel sealed between the program of the player and
//! this port, see [`crustline_net::door`]. The node passes them on to the game
//! and sends the answers back. The game server is not changed, and its own port
//! stays as it is.
//!
//! The game sees each player as a program on this machine, with an address that
//! no other player at the door has.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use crustline_net::datagrams::{Datagrams, MAX_PACKET, Peer, send_now};
use crustline_net::door::{Kind, Opener, Pass, Sealer, SessionId, Side, session_of};
use crustline_net::{files, random};
use crustline_relay::flows::Crowd;
use sha2::{Digest, Sha256};
use tokio::net::UdpSocket;
use tokio::task::{AbortHandle, JoinSet};

/// Someone who has been silent for this long has left. The program of the
/// player sends something even while the game is silent.
pub const SILENCE: Duration = Duration::from_secs(5 * 60);
const CLEANING: Duration = Duration::from_secs(10);
/// Most sessions at the same time, and those of one player: an earlier one may
/// still belong to a game that runs.
const MAX_SESSIONS: usize = 8192;
const MAX_SAME_PLAYER: usize = 4;
/// Most sessions in use from one address.
const MAX_SAME_ADDRESS: usize = 64;
/// Packets that one player may send per second, in the long run and at once.
const RATE: f64 = 2000.0;
const BURST: f64 = 2000.0;
/// How often a player is told that the session has ended. Packets can be lost.
const FAREWELLS: usize = 3;
/// How long the game may still talk to a player who has been shown out. It removes
/// the player itself then, and says why. Scripts of games ask for bans every two
/// seconds.
const LAST_WORDS: Duration = Duration::from_secs(3);
/// After a failure to read from the game, which usually does not run then.
const PAUSE: Duration = Duration::from_millis(5);

thread_local! {
    /// What comes from the game, and what goes to the player.
    static BUFFERS: RefCell<(Vec<u8>, Vec<u8>)> = RefCell::new((vec![0; MAX_PACKET], Vec::new()));
}

/// What has to survive a restart of the node, so that nobody is thrown out of
/// the game by it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Admission {
    pub session: SessionId,
    pub player: [u8; 32],
    pub key: [u8; 32],
}

/// A player at the door, as the game sees them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Visitor {
    pub player: [u8; 32],
    pub address: IpAddr,
}

pub struct Door {
    socket: Datagrams,
    /// What players are told.
    port: u16,
    game: SocketAddr,
    /// How often the node has started.
    start: u32,
    sessions: Mutex<Sessions>,
    /// One for each game that answers.
    answers: Mutex<JoinSet<()>>,
}

struct Sessions {
    by_id: HashMap<SessionId, Session>,
    /// Which player has an address.
    addresses: HashMap<Ipv4Addr, [u8; 32]>,
    crowd: Crowd,
}

struct Session {
    player: [u8; 32],
    address: Ipv4Addr,
    opener: Opener,
    way: Arc<Way>,
    game: Option<Game>,
    /// The address that has taken a place in the crowd.
    place: Option<IpAddr>,
    last: Instant,
    /// How many packets may still come at once.
    budget: f64,
}

/// The way back to the player.
struct Way {
    sealer: Sealer,
    peer: Mutex<Option<Peer>>,
}

struct Game {
    socket: Arc<UdpSocket>,
    answers: AbortHandle,
}

impl Drop for Game {
    fn drop(&mut self) {
        self.answers.abort();
    }
}

impl Door {
    /// `start` has to be a different number at each start of the node, and
    /// `admitted` are the sessions that were there before.
    pub fn open(
        listen: SocketAddr,
        public_port: Option<u16>,
        game: SocketAddr,
        start: u32,
        admitted: Vec<Admission>,
    ) -> Result<Self> {
        files::allow_many();
        let socket =
            Datagrams::bind(listen).with_context(|| format!("cannot open the door at {listen}"))?;
        let door = Self {
            port: public_port.unwrap_or(socket.local_addr()?.port()),
            socket,
            game,
            start,
            sessions: Mutex::new(Sessions {
                by_id: HashMap::new(),
                addresses: HashMap::new(),
                crowd: Crowd::new(MAX_SESSIONS, MAX_SAME_ADDRESS),
            }),
            answers: Mutex::default(),
        };
        for admission in admitted {
            lock(&door.sessions).add(&admission, start, Instant::now());
        }
        Ok(door)
    }

    /// What players are told.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Lets in a player who has signed in. Also returns the sessions that had to
    /// make room.
    pub fn admit(&self, player: [u8; 32]) -> Result<(Admission, Vec<SessionId>)> {
        let admission = Admission {
            session: random()?,
            player,
            key: random()?,
        };
        let mut sessions = lock(&self.sessions);
        let ended = sessions.make_room(&player);
        ensure!(
            sessions.by_id.len() < MAX_SESSIONS,
            "there are too many players at the door"
        );
        sessions.add(&admission, self.start, Instant::now());
        Ok((admission, ended))
    }

    pub fn pass(&self, admission: &Admission) -> Pass {
        Pass {
            port: self.port,
            session: admission.session,
            key: admission.key,
        }
    }

    /// Ends all sessions of a player, and returns them. The game hears nothing more
    /// of the player, but the player hears its last words.
    pub fn show_out(self: &Arc<Self>, player: &[u8; 32]) -> Vec<SessionId> {
        let mut sessions = lock(&self.sessions);
        let ended = sessions.of(player);
        for id in &ended {
            let Some(session) = sessions.remove(id) else {
                continue;
            };
            if session.game.is_none() {
                self.say_goodbye(&session);
                continue;
            }
            let door = self.clone();
            lock(&self.answers).spawn(async move {
                tokio::time::sleep(LAST_WORDS).await;
                door.say_goodbye(&session);
            });
        }
        ended
    }

    fn say_goodbye(&self, session: &Session) {
        let mut packet = Vec::new();
        for _ in 0..FAREWELLS {
            self.answer(&session.way, Kind::Closed, b"", &mut packet);
        }
    }

    /// Players whose game has come through the door and has not left.
    pub fn visitors(&self) -> Vec<Visitor> {
        let sessions = lock(&self.sessions);
        let present = sessions.by_id.values().filter_map(|session| {
            let address = session.game.as_ref()?.socket.local_addr().ok()?.ip();
            Some(Visitor {
                player: session.player,
                address,
            })
        });
        let mut visitors: Vec<_> = present.collect();
        visitors.sort_by_key(|visitor| (visitor.address, visitor.player));
        visitors.dedup();
        visitors
    }

    /// Passes packets on until `stop` completes. `ended` gets the sessions of
    /// those who have left.
    pub async fn run(
        self: Arc<Self>,
        ended: impl Fn(Vec<SessionId>),
        stop: impl Future<Output = ()>,
    ) {
        let mut packet = Vec::new();
        let receiving = self
            .socket
            .receive(|peer, sealed| self.arrive(peer, sealed, &mut packet));
        let cleaning = async {
            loop {
                tokio::time::sleep(CLEANING).await;
                let left = self.forget_silent(Instant::now());
                if !left.is_empty() {
                    ended(left);
                }
            }
        };
        tokio::select! {
            () = receiving => {}
            () = cleaning => {}
            () = stop => {}
        }
        // The next start needs the same ports, or the game would lose everybody.
        lock(&self.sessions).by_id.clear();
        let mut answers = std::mem::take(&mut *lock(&self.answers));
        answers.shutdown().await;
    }

    fn arrive(self: &Arc<Self>, peer: Peer, sealed: &mut [u8], packet: &mut Vec<u8>) {
        let mut guard = lock(&self.sessions);
        let sessions = &mut *guard;
        let session = session_of(sealed).and_then(|id| sessions.by_id.get_mut(&id));
        let Some(session) = session else {
            return;
        };
        let Some(opened) = session.opener.open(sealed) else {
            return;
        };
        if session.place.is_none() {
            let address = peer.address.ip();
            if !sessions.crowd.enter(address) {
                return;
            }
            session.place = Some(address);
        }
        if !session.may_send(Instant::now()) {
            return;
        }
        if opened.is_latest {
            // Players change their address, for example from Wi-Fi to a cable.
            // After a restart of the node, an old packet could count as the
            // latest one, but only until the next one of the player comes.
            *lock(&session.way.peer) = Some(peer);
        }
        match opened.kind {
            Kind::Alive => self.answer(&session.way, Kind::Alive, b"", packet),
            Kind::Game => match self.game_of(session) {
                // Fails while the game does not run.
                Ok(game) => drop(send_now(&game, opened.content, None)),
                Err(error) => eprintln!("cannot pass a player on to the game: {error}"),
            },
            Kind::Closed => {}
        }
    }

    fn game_of(self: &Arc<Self>, session: &mut Session) -> io::Result<Arc<UdpSocket>> {
        if let Some(game) = &session.game {
            return Ok(game.socket.clone());
        }
        let socket = Arc::new(connect(self.game, session)?);
        let answers = self.clone().pass_back(socket.clone(), session.way.clone());
        let answers = lock(&self.answers).spawn(answers);
        session.game = Some(Game {
            socket: socket.clone(),
            answers,
        });
        Ok(socket)
    }

    /// Sends what the game answers to one player.
    async fn pass_back(self: Arc<Self>, socket: Arc<UdpSocket>, way: Arc<Way>) {
        loop {
            if socket.readable().await.is_err() {
                return;
            }
            let read = BUFFERS.with_borrow_mut(|(buffer, packet)| {
                let length = socket.try_recv(buffer)?;
                self.answer(&way, Kind::Game, &buffer[..length], packet);
                Ok::<_, io::Error>(())
            });
            match read {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                // The player may still be there when the game is back.
                Err(_) => tokio::time::sleep(PAUSE).await,
            }
        }
    }

    fn answer(&self, way: &Way, kind: Kind, content: &[u8], packet: &mut Vec<u8>) {
        let peer = *lock(&way.peer);
        if let Some(peer) = peer {
            way.sealer.seal(kind, content, packet);
            self.socket.send(peer, packet);
        }
    }

    fn forget_silent(&self, now: Instant) -> Vec<SessionId> {
        while lock(&self.answers).try_join_next().is_some() {}
        let mut sessions = lock(&self.sessions);
        let silent = sessions
            .by_id
            .iter()
            .filter(|(_, session)| now.saturating_duration_since(session.last) > SILENCE);
        let silent: Vec<_> = silent.map(|(id, _)| *id).collect();
        for id in &silent {
            sessions.remove(id);
        }
        silent
    }
}

impl Sessions {
    fn add(&mut self, admission: &Admission, start: u32, now: Instant) {
        let Admission {
            session,
            player,
            key,
        } = admission;
        let address = self.address_for(player);
        self.addresses.insert(address, *player);
        let added = Session {
            player: *player,
            address,
            opener: Opener::new(key, Side::Player, *session),
            way: Arc::new(Way {
                sealer: Sealer::new(key, Side::Node, *session, start),
                peer: Mutex::default(),
            }),
            game: None,
            place: None,
            last: now,
            budget: BURST,
        };
        self.by_id.insert(*session, added);
    }

    fn remove(&mut self, id: &SessionId) -> Option<Session> {
        let session = self.by_id.remove(id)?;
        if let Some(place) = session.place {
            self.crowd.leave(place);
        }
        if self.of(&session.player).is_empty() {
            self.addresses.remove(&session.address);
        }
        Some(session)
    }

    fn of(&self, player: &[u8; 32]) -> Vec<SessionId> {
        let own = self.by_id.iter();
        let own = own.filter(|(_, session)| session.player == *player);
        own.map(|(id, _)| *id).collect()
    }

    /// Ends the quietest sessions of the player if there are too many, and the
    /// oldest one that nobody has used if the door is full.
    fn make_room(&mut self, player: &[u8; 32]) -> Vec<SessionId> {
        let mut own = self.of(player);
        own.sort_by_key(|id| self.by_id[id].last);
        own.truncate((own.len() + 1).saturating_sub(MAX_SAME_PLAYER));
        if own.is_empty() && self.by_id.len() >= MAX_SESSIONS {
            let unused = self.by_id.iter().filter(|(_, it)| it.place.is_none());
            own.extend(unused.min_by_key(|(_, it)| it.last).map(|(id, _)| *id));
        }
        for id in &own {
            self.remove(id);
        }
        own
    }

    /// The same one at every visit, unless somebody else has it at the moment.
    fn address_for(&self, player: &[u8; 32]) -> Ipv4Addr {
        let candidates = (0u32..).map(|attempt| {
            let hash = Sha256::digest([&player[..], &attempt.to_be_bytes()].concat());
            // Never 127.0.0.1, which games may trust.
            Ipv4Addr::new(127, 64 | hash[0] & 63, hash[1], hash[2].clamp(1, 254))
        });
        let is_free = |address: &Ipv4Addr| {
            let owner = self.addresses.get(address);
            owner.is_none_or(|owner| owner == player)
        };
        let mut free = candidates.filter(is_free);
        free.next().expect("there are more addresses than sessions")
    }
}

impl Session {
    fn may_send(&mut self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.budget = (self.budget + elapsed * RATE).min(BURST);
        self.last = now;
        let is_possible = self.budget >= 1.0;
        if is_possible {
            self.budget -= 1.0;
        }
        is_possible
    }
}

/// A socket for one session. After a restart of the node it has the same address
/// and port as before, so the game does not notice.
fn connect(game: SocketAddr, session: &Session) -> io::Result<UdpSocket> {
    let any: SocketAddr = match game {
        SocketAddr::V4(_) => ([0, 0, 0, 0], 0).into(),
        SocketAddr::V6(_) => ([0; 8], 0).into(),
    };
    let mut sources = Vec::new();
    if game.is_ipv4() && game.ip().is_loopback() {
        let hash = Sha256::digest(session.way.sealer.session());
        // Below those that systems give to others.
        let port = 1024 + u16::from_be_bytes([hash[0], hash[1]]) % 31_000;
        sources = vec![(session.address, port).into(), (session.address, 0).into()];
    }
    // Not every system has more than one local address.
    sources.push(any);
    let socket = std::net::UdpSocket::bind(&sources[..])?;
    socket.set_nonblocking(true)?;
    socket.connect(game)?;
    UdpSocket::from_std(socket)
}

/// Every change under these locks is a single step, so a panic elsewhere
/// leaves nothing half done.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn door() -> Door {
        let local = "127.0.0.1:0".parse().unwrap();
        Door::open(local, None, "127.0.0.1:9".parse().unwrap(), 1, Vec::new()).unwrap()
    }

    #[tokio::test]
    async fn every_player_has_an_own_address_that_stays() {
        let door = Arc::new(door());
        let address = |door: &Door, id| lock(&door.sessions).by_id[&id].address;
        let mut seen = std::collections::HashSet::new();
        for player in 0..5000u32 {
            let mut key = [0; 32];
            key[..4].copy_from_slice(&player.to_be_bytes());
            let (first, _) = door.admit(key).unwrap();
            let own = address(&door, first.session);
            assert!(own.is_loopback() && own.octets()[1] & 192 == 64);
            assert!(seen.insert(own));
        }
        let (again, _) = door.admit([0; 32]).unwrap();
        assert!(seen.contains(&address(&door, again.session)));
        // Nobody keeps an address after leaving.
        assert_eq!(door.show_out(&[0; 32]).len(), 2);
        door.forget_silent(Instant::now() + SILENCE + Duration::from_secs(1));
        assert!(lock(&door.sessions).addresses.is_empty());
    }

    #[tokio::test]
    async fn a_player_has_only_a_few_sessions() {
        let door = door();
        let (first, ended) = door.admit([1; 32]).unwrap();
        assert!(ended.is_empty());
        for _ in 1..MAX_SAME_PLAYER {
            assert!(door.admit([1; 32]).unwrap().1.is_empty());
        }
        assert_eq!(door.admit([1; 32]).unwrap().1, [first.session]);
    }
}
