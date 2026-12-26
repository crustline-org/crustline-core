//! What the two ends of a tunnel say to each other.

use std::net::{IpAddr, SocketAddr};

use anyhow::{Context, Result, bail};
use bytes::{BufMut, Bytes, BytesMut};
use crustline_core::cbor::{self, Value};
use quinn::{RecvStream, SendStream};

/// Names the version of the protocol when a connection is opened.
pub const ALPN: &[u8] = b"crustline-relay/1";
/// The largest payload of a UDP packet.
pub const MAX_PACKET: usize = 65_535;
/// A message at the beginning of a connection, and the answer to it.
pub const MAX_MESSAGE: usize = 4096;
const MALFORMED: &str = "a message is malformed";

/// What the node asks for when it opens a connection.
#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    /// Opens a tunnel.
    Join {
        /// The inception and the delegation.
        records: Vec<Vec<u8>>,
        signature: [u8; 64],
        wish: Ports,
    },
    /// Adds the connection for the packets of the game to a tunnel.
    Game { ticket: [u8; 32] },
}

/// Public ports of one server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ports {
    /// TCP.
    pub sign_in: u16,
    /// UDP and TCP.
    pub game: u16,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Grant {
    pub ticket: [u8; 32],
    pub ports: Ports,
}

impl Ports {
    fn to_value(self) -> Value {
        let ports = [self.sign_in, self.game];
        Value::Array(ports.map(|port| Value::Uint(port.into())).into())
    }

    fn from_value(value: &Value) -> Option<Self> {
        let Value::Array(items) = value else {
            return None;
        };
        let port = |index: usize| match items.get(index)? {
            Value::Uint(port) => u16::try_from(*port).ok(),
            _ => None,
        };
        Some(Self {
            sign_in: port(0)?,
            game: port(1)?,
        })
    }
}

impl Request {
    pub fn encode(self) -> Vec<u8> {
        let items = match self {
            Self::Join {
                records,
                signature,
                wish,
            } => vec![
                Value::text("join"),
                Value::Array(records.into_iter().map(Value::Bytes).collect()),
                Value::Bytes(signature.into()),
                wish.to_value(),
            ],
            Self::Game { ticket } => vec![Value::text("game"), Value::Bytes(ticket.into())],
        };
        cbor::encode(&Value::Array(items))
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let Ok(Value::Array(items)) = cbor::decode(bytes) else {
            bail!(MALFORMED);
        };
        // Later versions may add items.
        match &items[..] {
            [
                Value::Text(kind),
                Value::Array(records),
                Value::Bytes(signature),
                wish,
                ..,
            ] if kind == "join" => {
                let records = records.iter().map(|record| match record {
                    Value::Bytes(wire) => Some(wire.clone()),
                    _ => None,
                });
                Ok(Self::Join {
                    records: records.collect::<Option<_>>().context(MALFORMED)?,
                    signature: signature.as_slice().try_into().context(MALFORMED)?,
                    wish: Ports::from_value(wish).context(MALFORMED)?,
                })
            }
            [Value::Text(kind), Value::Bytes(ticket), ..] if kind == "game" => Ok(Self::Game {
                ticket: ticket.as_slice().try_into().context(MALFORMED)?,
            }),
            _ => bail!("the request is unknown"),
        }
    }
}

impl Grant {
    pub fn encode(&self) -> Vec<u8> {
        cbor::encode(&Value::Array(vec![
            Value::Bytes(self.ticket.into()),
            self.ports.to_value(),
        ]))
    }

    /// Reads the answer to [`Request::Join`], which can be a [`refusal`].
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        match cbor::decode(bytes) {
            Ok(Value::Array(items)) => match &items[..] {
                [Value::Bytes(ticket), ports, ..] => Ok(Self {
                    ticket: ticket.as_slice().try_into().context(MALFORMED)?,
                    ports: Ports::from_value(ports).context(MALFORMED)?,
                }),
                _ => bail!(MALFORMED),
            },
            Ok(Value::Text(reason)) => {
                bail!("the relay refuses: {}", reason.escape_debug())
            }
            _ => bail!(MALFORMED),
        }
    }
}

/// An answer that says no. The reason is for people.
pub fn refusal(reason: &str) -> Vec<u8> {
    cbor::encode(&Value::text(reason))
}

/// Which port a connection has come to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Door {
    SignIn,
    Game,
}

/// Announces a TCP connection of a player on a new stream.
pub async fn write_visitor(stream: &mut SendStream, door: Door, player: SocketAddr) -> Result<()> {
    let mut head = BytesMut::new();
    head.put_u8(match door {
        Door::SignIn => 0,
        Door::Game => 1,
    });
    let mut address = BytesMut::new();
    put_address(&mut address, player);
    head.put_u8(address.len() as u8);
    head.put(address);
    Ok(stream.write_all(&head).await?)
}

pub async fn read_visitor(stream: &mut RecvStream) -> Result<(Door, SocketAddr)> {
    let mut door = [0];
    stream.read_exact(&mut door).await?;
    let door = match door {
        [0] => Door::SignIn,
        [1] => Door::Game,
        _ => bail!("the kind of a connection is unknown"),
    };
    let address = Bytes::from(read_short(stream).await?);
    let (_, player) = split_address(address).context(MALFORMED)?;
    Ok((door, player))
}

/// Writes up to 255 bytes with their length.
pub async fn write_short(stream: &mut SendStream, bytes: &[u8]) -> Result<()> {
    let length = u8::try_from(bytes.len()).context("the text is too long")?;
    stream.write_all(&[length]).await?;
    Ok(stream.write_all(bytes).await?)
}

pub async fn read_short(stream: &mut RecvStream) -> Result<Vec<u8>> {
    let mut length = [0];
    stream.read_exact(&mut length).await?;
    let mut bytes = vec![0; length[0].into()];
    stream.read_exact(&mut bytes).await?;
    Ok(bytes)
}

/// A packet of the game with the address of its player. The address comes last,
/// so that the packet can be read or sent without being moved.
pub fn pack(packet: &[u8], player: SocketAddr) -> Bytes {
    let mut buffer = BytesMut::with_capacity(packet.len() + 19);
    buffer.put_slice(packet);
    put_address(&mut buffer, player);
    buffer.freeze()
}

/// 7 bytes for IPv4 and 19 for IPv6.
fn put_address(buffer: &mut BytesMut, address: SocketAddr) {
    let version = match address.ip().to_canonical() {
        IpAddr::V4(ip) => {
            buffer.put_slice(&ip.octets());
            4
        }
        IpAddr::V6(ip) => {
            buffer.put_slice(&ip.octets());
            6
        }
    };
    buffer.put_u16(address.port());
    buffer.put_u8(version);
}

/// The reverse of [`pack`].
pub fn split_address(mut packet: Bytes) -> Option<(Bytes, SocketAddr)> {
    let length = match packet.last()? {
        4 => 7,
        6 => 19,
        _ => return None,
    };
    let address = packet.split_off(packet.len().checked_sub(length)?);
    let (ip, port) = address[..length - 1].split_at(length - 3);
    let ip = match <[u8; 4]>::try_from(ip) {
        Ok(ip) => IpAddr::from(ip),
        Err(_) => IpAddr::from(<[u8; 16]>::try_from(ip).ok()?),
    };
    let port = u16::from_be_bytes(port.try_into().ok()?);
    Some((packet, SocketAddr::new(ip, port)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packet_keeps_its_player() {
        for player in ["192.0.2.7:27015", "[2001:db8::1]:1"] {
            let player: SocketAddr = player.parse().unwrap();
            for packet in [&b""[..], b"hello"] {
                let split = split_address(pack(packet, player)).unwrap();
                assert_eq!(split, (Bytes::from(packet), player));
            }
        }
        let mapped = pack(b"", "[::ffff:192.0.2.7]:9".parse().unwrap());
        assert_eq!(split_address(mapped).unwrap().1.to_string(), "192.0.2.7:9");
        for malformed in [&b""[..], &[4], &[1, 2, 3, 4, 5, 6], &[0; 30]] {
            assert_eq!(split_address(Bytes::from(malformed)), None);
        }
    }

    #[test]
    fn messages_survive() {
        let ports = Ports {
            sign_in: 7443,
            game: 7777,
        };
        let join = || Request::Join {
            records: vec![vec![1], vec![2, 3]],
            signature: [4; 64],
            wish: ports,
        };
        assert_eq!(Request::decode(&join().encode()).unwrap(), join());
        let game = || Request::Game { ticket: [5; 32] };
        assert_eq!(Request::decode(&game().encode()).unwrap(), game());
        let grant = Grant {
            ticket: [6; 32],
            ports,
        };
        assert_eq!(Grant::decode(&grant.encode()).unwrap(), grant);
        let error = Grant::decode(&refusal("no\nroom")).unwrap_err();
        assert_eq!(error.to_string(), "the relay refuses: no\\nroom");
        assert!(Request::decode(b"").is_err());
        assert!(Request::decode(&refusal("x")).is_err());
    }
}
