//! One server at a relay: everything between its public ports and its tunnel.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use crustline_core::record::Network;
use quinn::{Connection, RecvStream, SendStream};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::carry::carry;
use crate::flows::{Crowd, Flows};
use crate::lock;
use crate::ports::Doors;
use crate::quic::Packets;
use crate::relay::Hubs;
use crate::wire::{Door, MAX_PACKET, pack, read_short, split_address, write_short, write_visitor};

/// TCP connections of players at the same time, and those from one address.
const MAX_VISITORS: usize = 900;
const MAX_SAME_ADDRESS: usize = 32;
/// Connections of the node to Hubs at the same time.
const MAX_REQUESTS: usize = 64;
const CLEANING: Duration = Duration::from_secs(10);
/// After an error that may last, such as too many open files.
const PAUSE: Duration = Duration::from_millis(100);
/// For the beginning of a request.
const PATIENCE: Duration = Duration::from_secs(10);

/// Forwards everything until one of the connections of the tunnel ends.
pub async fn forward(
    control: Connection,
    game: Connection,
    doors: Doors,
    network: Network,
    hubs: Arc<Hubs>,
) -> Result<()> {
    let udp = Arc::new(UdpSocket::from_std(doors.game_udp)?);
    let packets = Packets::new(game.clone());
    let flows = Arc::new(Mutex::new(Flows::default()));
    let crowd = Arc::new(Mutex::new(Crowd::new(MAX_VISITORS, MAX_SAME_ADDRESS)));
    // Ends all of them when this function is left.
    let mut tasks = JoinSet::new();
    tasks.spawn(to_node(udp.clone(), packets.clone(), flows.clone()));
    tasks.spawn(to_players(packets.clone(), udp.clone(), flows.clone()));
    tasks.spawn(large_to_players(packets, udp, flows.clone()));
    for (listener, door) in [(doors.sign_in, Door::SignIn), (doors.game_tcp, Door::Game)] {
        tasks.spawn(accept(listener, door, control.clone(), crowd.clone()));
    }
    tasks.spawn(serve_node(control.clone(), network, hubs));
    tasks.spawn(async move {
        loop {
            tokio::time::sleep(CLEANING).await;
            lock(&flows).forget_silent(Instant::now());
        }
    });
    tokio::select! {
        _ = control.closed() => {}
        _ = game.closed() => {}
    }
    Ok(())
}

async fn to_node(udp: Arc<UdpSocket>, packets: Packets, flows: Arc<Mutex<Flows>>) {
    let mut buffer = vec![0; MAX_PACKET];
    loop {
        match udp.recv_from(&mut buffer).await {
            Ok((length, player)) => {
                if lock(&flows).arrive(player, Instant::now()) {
                    packets.send(pack(&buffer[..length], player));
                }
            }
            // Windows reports here that an earlier packet could not be
            // delivered.
            Err(_) => tokio::task::yield_now().await,
        }
    }
}

async fn to_players(packets: Packets, udp: Arc<UdpSocket>, flows: Arc<Mutex<Flows>>) {
    while let Ok(packet) = packets.receive().await {
        send_to_player(packet, &udp, &flows).await;
    }
}

async fn large_to_players(packets: Packets, udp: Arc<UdpSocket>, flows: Arc<Mutex<Flows>>) {
    let mut reading = JoinSet::new();
    while let Ok(packet) = packets.accept_large().await {
        while reading.try_join_next().is_some() {}
        let (udp, flows) = (udp.clone(), flows.clone());
        reading.spawn(async move {
            if let Some(packet) = packet.read().await {
                send_to_player(packet, &udp, &flows).await;
            }
        });
    }
}

async fn send_to_player(packet: Bytes, udp: &UdpSocket, flows: &Mutex<Flows>) {
    let Some((packet, player)) = split_address(packet) else {
        return;
    };
    let address = lock(flows).find(player);
    if let Some(address) = address {
        // A packet that the system does not take is lost, as on any network.
        let _ = udp.send_to(&packet, address).await;
    }
}

/// Passes on the TCP connections that come to one of the ports.
async fn accept(listener: TcpListener, door: Door, control: Connection, crowd: Arc<Mutex<Crowd>>) {
    let mut visitors = JoinSet::new();
    loop {
        while visitors.try_join_next().is_some() {}
        let Ok((stream, player)) = listener.accept().await else {
            tokio::time::sleep(PAUSE).await;
            continue;
        };
        if !lock(&crowd).enter(player.ip()) {
            continue;
        }
        let place = Place {
            crowd: crowd.clone(),
            player,
        };
        let control = control.clone();
        visitors.spawn(async move {
            // What goes wrong here concerns only this player.
            let _ = pass_on(stream, door, player, control).await;
            drop(place);
        });
    }
}

struct Place {
    crowd: Arc<Mutex<Crowd>>,
    player: SocketAddr,
}

impl Drop for Place {
    fn drop(&mut self) {
        lock(&self.crowd).leave(self.player.ip());
    }
}

async fn pass_on(
    stream: TcpStream,
    door: Door,
    player: SocketAddr,
    control: Connection,
) -> Result<()> {
    let (mut send, receive) = control.open_bi().await?;
    write_visitor(&mut send, door, player).await?;
    carry(stream, send, receive).await
}

/// Connects the node to Hubs, which then do not see its address.
async fn serve_node(control: Connection, network: Network, hubs: Arc<Hubs>) {
    let places = Arc::new(Semaphore::new(MAX_REQUESTS));
    let mut requests = JoinSet::new();
    while let Ok((send, receive)) = control.accept_bi().await {
        while requests.try_join_next().is_some() {}
        if let Ok(place) = places.clone().try_acquire_owned() {
            let hubs = hubs.clone();
            requests.spawn(async move {
                let _ = connect(send, receive, network, &hubs).await;
                drop(place);
            });
        }
    }
}

async fn connect(
    mut send: SendStream,
    mut receive: RecvStream,
    network: Network,
    hubs: &Hubs,
) -> Result<()> {
    let hub = async {
        let target = tokio::time::timeout(PATIENCE, read_short(&mut receive)).await??;
        let target = String::from_utf8(target)?;
        let (host, port) = target
            .rsplit_once(' ')
            .context("expected a host and a port")?;
        let port: u16 = port.parse()?;
        ensure!(!host.is_empty(), "expected a host and a port");
        hubs.connect(host, port, network).await
    };
    match hub.await {
        Ok(stream) => {
            write_short(&mut send, b"").await?;
            carry(stream, send, receive).await
        }
        Err(error) => {
            let reason = format!("{error:#}");
            let length = reason.len().min(255);
            write_short(&mut send, &reason.as_bytes()[..length]).await?;
            send.finish()?;
            Ok(())
        }
    }
}
