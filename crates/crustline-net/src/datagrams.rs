//! A UDP socket for packets that the network must not split.
//!
//! A packet that is too long is lost instead. Games that look for the longest
//! possible packet, such as those with QUIC, find it that way.

use std::io::{self, ErrorKind, IoSliceMut};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use quinn_udp::{BATCH_SIZE, RecvMeta, Transmit, UdpSockRef, UdpSocketState};
use socket2::SockRef;
use tokio::io::Interest;
use tokio::net::UdpSocket;

/// The longest packet that UDP can carry.
pub const MAX_PACKET: usize = 1 << 16;
/// For packets that wait in the system. It may give less.
const WAITING: usize = 4 << 20;
/// After a failure that has nothing to do with a single packet.
const PAUSE: Duration = Duration::from_millis(10);

pub struct Datagrams {
    socket: UdpSocket,
    state: UdpSocketState,
}

/// Sends a packet on an ordinary socket, or loses it if the system has no room
/// for it. Without `to`, the socket has to be connected.
///
/// `try_send` of tokio would lose the first packet of every new socket, because
/// tokio does not know yet that there is room.
pub fn send_now(socket: &UdpSocket, packet: &[u8], to: Option<SocketAddr>) -> io::Result<()> {
    let socket = SockRef::from(socket);
    match to {
        Some(to) => socket.send_to(packet, &to.into()),
        None => socket.send(packet),
    }
    .map(drop)
}

/// The other end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peer {
    pub address: SocketAddr,
    /// To which address of this machine it has sent. Answers come from there.
    pub to: Option<IpAddr>,
}

impl From<SocketAddr> for Peer {
    fn from(address: SocketAddr) -> Self {
        Self { address, to: None }
    }
}

impl Datagrams {
    pub fn bind(address: SocketAddr) -> io::Result<Self> {
        let socket = std::net::UdpSocket::bind(address)?;
        let state = UdpSocketState::new(UdpSockRef::from(&socket))?;
        let _ = state.set_recv_buffer_size(UdpSockRef::from(&socket), WAITING);
        let _ = state.set_send_buffer_size(UdpSockRef::from(&socket), WAITING);
        socket.set_nonblocking(true)?;
        let socket = UdpSocket::from_std(socket)?;
        Ok(Self { socket, state })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    /// Sends a packet, or loses it if the system has no room for it.
    pub fn send(&self, peer: Peer, packet: &[u8]) {
        let transmit = Transmit {
            destination: peer.address,
            ecn: None,
            contents: packet,
            segment_size: None,
            src_ip: peer.to,
        };
        // As with any network, the sender learns nothing.
        let _ = self.state.send(UdpSockRef::from(&self.socket), &transmit);
    }

    /// Hands over every packet that comes. Does not return.
    pub async fn receive(&self, mut packet: impl FnMut(Peer, &mut [u8])) {
        let mut buffers = vec![vec![0; MAX_PACKET]; BATCH_SIZE];
        let mut metas = [RecvMeta::default(); BATCH_SIZE];
        loop {
            let receive = self.socket.async_io(Interest::READABLE, || {
                let mut slices: Vec<_> = buffers.iter_mut().map(|b| IoSliceMut::new(b)).collect();
                self.state
                    .recv(UdpSockRef::from(&self.socket), &mut slices, &mut metas)
            });
            let count = match receive.await {
                Ok(count) => count,
                // Windows reports here that an earlier packet has not arrived.
                Err(error) if error.kind() == ErrorKind::ConnectionReset => continue,
                Err(_) => {
                    tokio::time::sleep(PAUSE).await;
                    continue;
                }
            };
            for (meta, buffer) in metas.iter().zip(&mut buffers).take(count) {
                let peer = Peer {
                    address: meta.addr,
                    to: meta.dst_ip,
                };
                // The system joins packets of the same length.
                let joined = &mut buffer[..meta.len];
                joined
                    .chunks_mut(meta.stride.max(1))
                    .for_each(|one| packet(peer, one));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc;

    use super::*;

    #[tokio::test]
    async fn packets_keep_their_borders() {
        let one = Datagrams::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let other = Datagrams::bind("0.0.0.0:0".parse().unwrap()).unwrap();
        let (from, port) = (
            one.local_addr().unwrap(),
            other.local_addr().unwrap().port(),
        );
        let target = SocketAddr::from(([127, 0, 0, 1], port));
        let (sender, mut packets) = mpsc::unbounded_channel();
        let receiving = async {
            other
                .receive(|peer, packet| sender.send((peer, packet.to_vec())).unwrap())
                .await;
        };
        let sending = async {
            for length in [1, 1200, 1200, 30_000, 7] {
                one.send(target.into(), &vec![length as u8; length]);
                let (peer, packet) = packets.recv().await.unwrap();
                assert_eq!(peer.address, from);
                assert_eq!(packet, vec![length as u8; length]);
            }
        };
        tokio::select! {
            () = receiving => {}
            () = sending => {}
        }
    }
}
