//! The encrypted connections of a tunnel.
//!
//! A tunnel has two of them. One carries TCP connections and slows down when
//! the network is full, as every download should. The other carries only the
//! packets of the game and does not: the game sends as much as it would
//! without a relay, and holding its packets back would only make them late.
//! With a single connection, one download could slow down the game.

use std::any::Any;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use crustline_net::tls::{Certificate, Channel, client_config};
use quinn::congestion::{Controller, ControllerFactory, Cubic, CubicConfig};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn::{
    AckFrequencyConfig, Connection, Endpoint, EndpointConfig, MtuDiscoveryConfig, RecvStream,
    SendDatagramError, TokioRuntime, TransportConfig, VarInt,
};
use socket2::{Domain, Protocol, SockRef, Socket, Type};
use tokio::sync::Semaphore;

use crate::wire::{ALPN, MAX_PACKET};

/// A tunnel without any sign of life for this long has failed.
const IDLE: Duration = Duration::from_secs(10);
const KEEP_ALIVE: Duration = Duration::from_secs(3);
/// Bytes of game packets that may be under way. Enough for 1 Gbit/s with a
/// round trip of 128 ms.
const GAME_WINDOW: u64 = 16 << 20;
/// For packets that wait to be sent, such as when a game sends to all players
/// at once. The oldest are dropped when it is full.
const PACKET_BUFFER: usize = 2 << 20;
/// Of the system, for each socket with the packets of many players.
const SOCKET_BUFFER: usize = 4 << 20;
/// Packets that are too large for one datagram and are being sent.
const LARGE_PACKETS: usize = 64;

/// Slows down like any other connection until it is told not to.
#[derive(Clone)]
struct Pace {
    ordinary: Cubic,
    is_steady: Arc<AtomicBool>,
}

struct PaceFactory;

impl ControllerFactory for PaceFactory {
    fn build(self: Arc<Self>, now: Instant, mtu: u16) -> Box<dyn Controller> {
        Box::new(Pace {
            ordinary: Cubic::new(Arc::new(CubicConfig::default()), now, mtu),
            is_steady: Arc::default(),
        })
    }
}

impl Controller for Pace {
    fn on_sent(&mut self, now: Instant, bytes: u64, last_packet_number: u64) {
        self.ordinary.on_sent(now, bytes, last_packet_number);
    }

    fn on_ack(
        &mut self,
        now: Instant,
        sent: Instant,
        bytes: u64,
        app_limited: bool,
        rtt: &quinn_proto::RttEstimator,
    ) {
        self.ordinary.on_ack(now, sent, bytes, app_limited, rtt);
    }

    fn on_end_acks(
        &mut self,
        now: Instant,
        in_flight: u64,
        app_limited: bool,
        largest: Option<u64>,
    ) {
        self.ordinary
            .on_end_acks(now, in_flight, app_limited, largest);
    }

    fn on_congestion_event(
        &mut self,
        now: Instant,
        sent: Instant,
        is_persistent: bool,
        lost_bytes: u64,
    ) {
        self.ordinary
            .on_congestion_event(now, sent, is_persistent, lost_bytes);
    }

    fn on_mtu_update(&mut self, mtu: u16) {
        self.ordinary.on_mtu_update(mtu);
    }

    fn window(&self) -> u64 {
        if self.is_steady.load(Ordering::Relaxed) {
            GAME_WINDOW
        } else {
            self.ordinary.window()
        }
    }

    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(self.clone())
    }

    fn initial_window(&self) -> u64 {
        self.ordinary.initial_window()
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

/// From now on, this side sends without slowing down. For the packets of a game.
pub fn keep_pace(connection: &Connection) {
    let state = connection.congestion_state().into_any();
    if let Ok(pace) = state.downcast::<Pace>() {
        // Shared with the original.
        pace.is_steady.store(true, Ordering::Relaxed);
    }
}

fn transport() -> Arc<TransportConfig> {
    let mut mtu = MtuDiscoveryConfig::default();
    // An Ethernet frame without the headers of IPv4 and UDP.
    mtu.upper_bound(1472);
    let mut acknowledgements = AckFrequencyConfig::default();
    acknowledgements.ack_eliciting_threshold(VarInt::from_u32(10));
    let mut config = TransportConfig::default();
    config
        .max_idle_timeout(Some(IDLE.try_into().expect("a short time")))
        .keep_alive_interval(Some(KEEP_ALIVE))
        .mtu_discovery_config(Some(mtu))
        .ack_frequency_config(Some(acknowledgements))
        .datagram_send_buffer_size(PACKET_BUFFER)
        .datagram_receive_buffer_size(Some(PACKET_BUFFER))
        .stream_receive_window(VarInt::from_u32(4 << 20))
        .receive_window(VarInt::from_u32(16 << 20))
        .send_window(16 << 20)
        .max_concurrent_bidi_streams(VarInt::from_u32(1024))
        .max_concurrent_uni_streams(VarInt::from_u32(LARGE_PACKETS as u32))
        .congestion_controller_factory(Arc::new(PaceFactory));
    Arc::new(config)
}

/// Listens for nodes.
pub fn listen(address: SocketAddr, certificate: &Certificate) -> Result<Endpoint> {
    let mut tls = certificate.config();
    tls.alpn_protocols = vec![ALPN.into()];
    let tls = QuicServerConfig::try_from(tls)?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(tls));
    config.transport_config(transport());
    let socket = udp_socket(address).with_context(|| format!("cannot listen on {address}"))?;
    let runtime = Arc::new(TokioRuntime);
    let endpoint = Endpoint::new(EndpointConfig::default(), Some(config), socket, runtime)?;
    Ok(endpoint)
}

/// Opens connections only to the relay with this key.
pub fn dial(relay: SocketAddr, id: Channel) -> Result<Endpoint> {
    let mut tls = client_config(Some(id))?;
    tls.alpn_protocols = vec![ALPN.into()];
    let mut config = quinn::ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls)?));
    config.transport_config(transport());
    let any: SocketAddr = match relay {
        SocketAddr::V4(_) => ([0, 0, 0, 0], 0).into(),
        SocketAddr::V6(_) => ([0; 8], 0).into(),
    };
    let runtime = Arc::new(TokioRuntime);
    let socket = udp_socket(any)?;
    if cfg!(any(target_os = "linux", windows)) {
        // The system then drops what others send, so nobody finds the node by
        // trying addresses. Not every system can still send afterwards.
        socket.connect(relay)?;
    }
    let mut endpoint = Endpoint::new(EndpointConfig::default(), None, socket, runtime)?;
    endpoint.set_default_client_config(config);
    Ok(endpoint)
}

/// A socket with room for the packets of many players.
pub fn udp_socket(address: SocketAddr) -> std::io::Result<UdpSocket> {
    let socket = Socket::new(
        Domain::for_address(address),
        Type::DGRAM,
        Some(Protocol::UDP),
    )?;
    if address.is_ipv6() {
        // On all systems, `[::]` stands for IPv4 as well.
        socket.set_only_v6(false)?;
    }
    // The system may give less.
    let _ = socket.set_recv_buffer_size(SOCKET_BUFFER);
    let _ = socket.set_send_buffer_size(SOCKET_BUFFER);
    socket.set_nonblocking(true)?;
    socket.bind(&address.into())?;
    Ok(socket.into())
}

/// How much of [`SOCKET_BUFFER`] the system gives, if it is not all of it.
pub fn small_buffer(socket: &UdpSocket) -> Option<usize> {
    let size = SockRef::from(socket).recv_buffer_size().ok()?;
    (size < SOCKET_BUFFER).then_some(size)
}

/// A value that only the two ends of this connection know.
pub fn binding(connection: &Connection) -> Result<[u8; 32]> {
    let mut binding = [0; 32];
    connection
        .export_keying_material(&mut binding, b"crustline/v1/tunnel", b"")
        .ok()
        .context("the connection has no key")?;
    Ok(binding)
}

/// Sends packets of the game, and loses those for which there is no room.
#[derive(Clone)]
pub struct Packets {
    connection: Connection,
    large: Arc<Semaphore>,
}

impl Packets {
    pub fn new(connection: Connection) -> Self {
        Self {
            connection,
            large: Arc::new(Semaphore::new(LARGE_PACKETS)),
        }
    }

    pub fn send(&self, packet: Bytes) {
        if let Err(SendDatagramError::TooLarge) = self.connection.send_datagram(packet.clone())
            && let Ok(place) = self.large.clone().try_acquire_owned()
        {
            // A stream of its own does not wait for the others.
            let connection = self.connection.clone();
            tokio::spawn(async move {
                if let Ok(mut stream) = connection.open_uni().await
                    && stream.write_all(&packet).await.is_ok()
                {
                    let _ = stream.finish();
                    let _ = stream.stopped().await;
                }
                drop(place);
            });
        }
    }

    /// The next packet that was small enough for a datagram.
    pub async fn receive(&self) -> Result<Bytes> {
        Ok(self.connection.read_datagram().await?)
    }

    /// The next one that was not. It can be read while others arrive.
    pub async fn accept_large(&self) -> Result<LargePacket> {
        Ok(LargePacket(self.connection.accept_uni().await?))
    }
}

pub struct LargePacket(RecvStream);

impl LargePacket {
    /// `None` if it does not arrive as a whole.
    pub async fn read(mut self) -> Option<Bytes> {
        let read = self.0.read_to_end(MAX_PACKET + 32);
        let packet = tokio::time::timeout(IDLE, read).await.ok()?.ok()?;
        Some(packet.into())
    }
}

/// Asks for something on a new stream and reads the whole answer.
pub async fn ask(connection: &Connection, request: &[u8], limit: usize) -> Result<Vec<u8>> {
    let (mut send, mut receive) = connection.open_bi().await?;
    send.write_all(request).await?;
    send.finish()?;
    let answer = receive.read_to_end(limit).await?;
    ensure!(!answer.is_empty(), "the relay gives no answer");
    Ok(answer)
}
