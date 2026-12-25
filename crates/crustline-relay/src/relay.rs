//! The relay itself: admits servers and gives them ports.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use crustline_core::record::{Network, Record, SubjectId};
use crustline_core::tunnel::Arrival;
use crustline_net::hello::{self, current_key};
use crustline_net::outgoing::{self, AddressRange};
use crustline_net::tls::{self, Certificate, Channel};
use crustline_net::{files, random, system_clock};
use quinn::{Connection, Endpoint, Incoming, SendStream, VarInt};
use tokio::net::TcpStream;
use tokio::sync::{Semaphore, oneshot, watch};
use tokio::task::JoinSet;

use crate::lock;
use crate::ports::{Doors, PortBook};
use crate::quic::{binding, keep_pace, listen, small_buffer, udp_socket};
use crate::session::forward;
use crate::wire::{Grant, MAX_MESSAGE, Ports, Request, refusal};

/// Connections at the same time that have not joined yet.
const MAX_NEWCOMERS: usize = 256;
/// For a connection to say what it wants, and for a tunnel to be complete.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long a Hub does not have to prove again that it is one.
const PROOF_LIFETIME: Duration = Duration::from_secs(60 * 60);
const MAX_PROVEN: usize = 1000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Servers at the same time, if everybody may use the relay.
const MAX_SERVERS: usize = 100;

pub struct Options {
    /// Where nodes open their tunnels (UDP). Players are served on the same IP
    /// address.
    pub listen: SocketAddr,
    /// File with the key by which nodes recognize the relay.
    pub key: PathBuf,
    /// Public ports for the servers.
    pub ports: RangeInclusive<u16>,
    /// File with the ports that servers have had.
    pub port_book: PathBuf,
    pub admission: Admission,
    /// Networks that are not public, but may have Hubs.
    pub allowed_networks: Vec<AddressRange>,
}

/// Who may use the relay.
pub enum Admission {
    Servers(HashSet<SubjectId>),
    Everybody,
}

pub struct Relay {
    endpoint: Endpoint,
    id: Channel,
    state: Arc<State>,
}

struct State {
    admission: Admission,
    ports: tokio::sync::Mutex<PortBook>,
    seats: Mutex<HashMap<SubjectId, Seat>>,
    /// Tunnels that wait for their second connection.
    incomplete: Mutex<HashMap<[u8; 32], oneshot::Sender<Connection>>>,
    hubs: Arc<Hubs>,
}

/// The present tunnel of a server.
struct Seat {
    control: Connection,
    /// Completes when the ports are free again.
    gone: watch::Receiver<()>,
}

impl Relay {
    pub fn bind(options: Options) -> Result<Self> {
        files::allow_many();
        let certificate = Certificate::open(&options.key)?;
        let ports = PortBook::open(options.listen.ip(), options.ports, options.port_book)?;
        Ok(Self {
            endpoint: listen(options.listen, &certificate)?,
            id: certificate.channel(),
            state: Arc::new(State {
                admission: options.admission,
                ports: tokio::sync::Mutex::new(ports),
                seats: Mutex::default(),
                incomplete: Mutex::default(),
                hubs: Arc::new(Hubs {
                    allowed: options.allowed_networks,
                    proven: Mutex::default(),
                }),
            }),
        })
    }

    pub fn id(&self) -> Channel {
        self.id
    }

    /// How many bytes of packets the system keeps for a socket, if it is less
    /// than a busy relay needs.
    pub fn small_buffer(&self) -> Option<usize> {
        let any = SocketAddr::new(self.endpoint.local_addr().ok()?.ip(), 0);
        small_buffer(&udp_socket(any).ok()?)
    }

    pub fn local_addr(&self) -> Result<SocketAddr> {
        Ok(self.endpoint.local_addr()?)
    }

    /// Serves until `stop` completes.
    pub async fn run(self, stop: impl Future<Output = ()>) {
        let newcomers = Arc::new(Semaphore::new(MAX_NEWCOMERS));
        let mut tasks = JoinSet::new();
        tokio::pin!(stop);
        loop {
            let incoming = tokio::select! {
                incoming = self.endpoint.accept() => incoming,
                Some(_) = tasks.join_next() => continue,
                () = &mut stop => break,
            };
            let Some(incoming) = incoming else {
                break;
            };
            // Nothing is kept for an address that somebody may have made up.
            if !incoming.remote_address_validated() {
                let _ = incoming.retry();
                continue;
            }
            let Ok(place) = newcomers.clone().try_acquire_owned() else {
                incoming.refuse();
                continue;
            };
            let state = self.state.clone();
            tasks.spawn(async move {
                let arrival = tokio::time::timeout(PATIENCE, arrive(incoming, &state)).await;
                drop(place);
                // What goes wrong before that concerns only the other side.
                if let Ok(Ok(Some(newcomer))) = arrival {
                    state.serve(newcomer).await;
                }
            });
        }
        // First and at once. Otherwise a tunnel could end by itself because its
        // other connection is closed, and give that as the reason.
        for seat in lock(&self.state.seats).values() {
            seat.control.close(VarInt::from_u32(0), b"the relay stops");
        }
        self.endpoint.close(VarInt::from_u32(0), b"the relay stops");
        let _ = tokio::time::timeout(Duration::from_secs(1), self.endpoint.wait_idle()).await;
        // Then the ports are free when this returns.
        tasks.shutdown().await;
    }
}

/// A node that has proven which server it belongs to.
struct Newcomer {
    server: SubjectId,
    network: Network,
    wish: Ports,
    control: Connection,
    answer: SendStream,
}

/// Returns nothing for the second connection of a tunnel.
async fn arrive(incoming: Incoming, state: &State) -> Result<Option<Newcomer>> {
    let connection = incoming.await?;
    let (mut answer, mut request) = connection.accept_bi().await?;
    let request = request.read_to_end(MAX_MESSAGE).await?;
    match Request::decode(&request)? {
        Request::Game { ticket } => {
            let tunnel = lock(&state.incomplete).remove(&ticket);
            let tunnel = tunnel.context("the ticket is unknown")?;
            keep_pace(&connection);
            answer.write_all(b"\x80").await?;
            answer.finish()?;
            // It ends if nobody takes it.
            let _ = tunnel.send(connection);
            Ok(None)
        }
        Request::Join {
            records,
            signature,
            wish,
        } => match admit(&records, &signature, &connection, &state.admission) {
            Ok((server, network)) => Ok(Some(Newcomer {
                server,
                network,
                wish,
                control: connection,
                answer,
            })),
            Err(error) => {
                refuse(answer, &error).await;
                Ok(None)
            }
        },
    }
}

/// Tells the node why it cannot stay, and waits until it knows.
async fn refuse(mut answer: SendStream, error: &anyhow::Error) {
    let refused = async {
        answer.write_all(&refusal(&format!("{error:#}"))).await?;
        answer.finish()?;
        answer.stopped().await?;
        Ok::<_, anyhow::Error>(())
    };
    let _ = tokio::time::timeout(PATIENCE, refused).await;
}

fn admit(
    records: &[Vec<u8>],
    signature: &[u8; 64],
    connection: &Connection,
    admission: &Admission,
) -> Result<(SubjectId, Network)> {
    let malformed = |code| anyhow!("the identity is not valid: {code}");
    let first = records.first().context("the identity is missing")?;
    let network = Record::parse(first).map_err(malformed)?.network();
    let (server, key) = current_key(network, records, system_clock()).map_err(malformed)?;
    let arrival = Arrival {
        network,
        server,
        binding: binding(connection)?,
    };
    ensure!(
        arrival.is_signed_by(&key, signature),
        "the signature is wrong"
    );
    if let Admission::Servers(servers) = admission {
        ensure!(
            servers.contains(&server),
            "this server is not on the list of the relay"
        );
    }
    Ok((server, network))
}

impl State {
    /// Keeps a tunnel until it ends. A server that comes again, such as after a
    /// restart, takes the place of its older tunnel.
    async fn serve(&self, newcomer: Newcomer) {
        let Newcomer {
            server,
            network,
            wish,
            control,
            answer,
        } = newcomer;
        let name = hex::encode(server.0);
        let (staying, gone) = watch::channel(());
        let before = {
            let mut seats = lock(&self.seats);
            if seats.len() >= MAX_SERVERS
                && !seats.contains_key(&server)
                && matches!(self.admission, Admission::Everybody)
            {
                Err(anyhow!("the relay is full"))
            } else {
                let control = control.clone();
                Ok(seats.insert(server, Seat { control, gone }))
            }
        };
        let before = match before {
            Ok(before) => before,
            Err(error) => return refuse(answer, &error).await,
        };
        if let Some(Seat { control, mut gone }) = before {
            control.close(VarInt::from_u32(0), b"the server has come again");
            while gone.changed().await.is_ok() {}
        }
        match self.open(server, wish, &control, answer).await {
            Ok((game, doors)) => {
                let Ports {
                    sign_in,
                    game: port,
                } = doors.ports;
                println!("server {name} is here: game on port {port}, sign-in on port {sign_in}");
                let hubs = self.hubs.clone();
                if let Err(error) = forward(control.clone(), game, doors, network, hubs).await {
                    eprintln!("server {name}: {error:#}");
                }
                println!("server {name} has left");
            }
            Err(error) => eprintln!("server {name} cannot be served: {error:#}"),
        }
        control.close(VarInt::from_u32(0), b"the tunnel ends");
        lock(&self.seats).retain(|_, seat| seat.control.stable_id() != control.stable_id());
        drop(staying);
    }

    /// Gives the server its ports and waits for the rest of its tunnel.
    async fn open(
        &self,
        server: SubjectId,
        wish: Ports,
        control: &Connection,
        mut answer: SendStream,
    ) -> Result<(Connection, Doors)> {
        if let Some(reason) = control.close_reason() {
            bail!(reason);
        }
        let present = lock(&self.seats).keys().copied().collect();
        let mut ports = self.ports.lock().await;
        let doors = ports.give(server, wish, &present, system_clock()).await;
        drop(ports);
        let doors = match doors {
            Ok(doors) => doors,
            Err(error) => {
                refuse(answer, &error).await;
                return Err(error);
            }
        };
        let ticket = random()?;
        let (sender, complete) = oneshot::channel();
        lock(&self.incomplete).insert(ticket, sender);
        let game = async {
            let grant = Grant {
                ticket,
                ports: doors.ports,
            };
            answer.write_all(&grant.encode()).await?;
            answer.finish()?;
            Ok::<_, anyhow::Error>(complete.await?)
        };
        let game = tokio::time::timeout(PATIENCE, game).await;
        lock(&self.incomplete).remove(&ticket);
        Ok((game.context("the tunnel stays incomplete")??, doors))
    }
}

/// Where nodes may connect to through the relay.
pub struct Hubs {
    allowed: Vec<AddressRange>,
    /// Addresses that belong to a Hub, and until when that is taken for granted.
    proven: Mutex<HashMap<SocketAddr, Instant>>,
}

impl Hubs {
    /// Connects only to an address where a Hub proves its identity, because the
    /// relay must not help to reach anything else.
    pub async fn connect(&self, host: &str, port: u16, network: Network) -> Result<TcpStream> {
        ensure!(
            port == 443 || port >= 1024,
            "a Hub cannot have the port {port}"
        );
        let resolve = outgoing::resolve(host, port, &self.allowed);
        let addresses = tokio::time::timeout(CONNECT_TIMEOUT, resolve)
            .await
            .context("the name of the Hub is not found in time")??;
        let mut result = Err(anyhow!("the Hub has no address"));
        for address in addresses.into_iter().take(2) {
            result = self.try_connect(address, network).await;
            if result.is_ok() {
                break;
            }
        }
        result
    }

    async fn try_connect(&self, address: SocketAddr, network: Network) -> Result<TcpStream> {
        let now = Instant::now();
        let is_proven = lock(&self.proven)
            .get(&address)
            .is_some_and(|until| *until > now);
        if !is_proven {
            let prove = async {
                let mut connection = tls::Connection::open(address).await?;
                hello::verify(&mut connection, network, None).await
            };
            tokio::time::timeout(2 * CONNECT_TIMEOUT, prove)
                .await
                .context("no Hub proves its identity there in time")?
                .context("no Hub proves its identity there")?;
            let mut proven = lock(&self.proven);
            proven.retain(|_, until| *until > now);
            if proven.len() < MAX_PROVEN {
                proven.insert(address, now + PROOF_LIFETIME);
            }
        }
        let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(address)).await;
        Ok(stream.context("the Hub does not answer in time")??)
    }
}
