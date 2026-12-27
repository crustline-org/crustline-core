//! The packets of the door: a UDP port of the node through which players who
//! have signed in reach the game server.
//!
//! Every packet of the game travels inside a sealed one. The key comes with the
//! sign-in, so nobody else can send packets for the player, read them, or send
//! an old one again.
//!
//! ```text
//! kind (1) | session (6) | number (8) | content | tag (16)
//! ```
//!
//! That adds 31 bytes. So a packet of 1200 bytes, which every QUIC connection
//! needs, still fits into the smallest packet that IPv6 guarantees.
//!
//! The format is provisional.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use crustline_core::cbor::Value;
use sha2::{Digest, Sha256};

/// How much longer a sealed packet is.
pub const OVERHEAD: usize = HEADER + TAG;

const HEADER: usize = 15;
const TAG: usize = 16;
/// How many packets may overtake another one.
const WINDOW: u64 = u128::BITS as u64;
/// Numbers for each start of the node, see [`Sealer::new`].
const NUMBERS_PER_START: u32 = 40;

/// Names a session. It is not secret.
pub type SessionId = [u8; 6];

/// With what a player passes the door. Whoever has it is taken for the player.
#[derive(Clone, PartialEq, Eq)]
pub struct Pass {
    /// Where the door is, at the address of the sign-in (UDP).
    pub port: u16,
    pub session: SessionId,
    pub key: [u8; 32],
}

impl fmt::Debug for Pass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut text = f.debug_struct("Pass");
        text.field("port", &self.port).finish_non_exhaustive()
    }
}

impl Pass {
    pub fn to_value(&self) -> Value {
        let fields = [
            Value::Uint(self.port.into()),
            Value::Bytes(self.session.into()),
            Value::Bytes(self.key.into()),
        ];
        Value::Map((0..).map(Value::Uint).zip(fields).collect())
    }

    /// Unknown fields are ignored.
    pub fn from_value(value: &Value) -> Option<Self> {
        let Value::Map(entries) = value else {
            return None;
        };
        let field = |number| {
            let mut entries = entries.iter();
            let found = entries.find(|(key, _)| *key == Value::Uint(number));
            found.map(|(_, value)| value)
        };
        let (Value::Uint(port), Value::Bytes(session), Value::Bytes(key)) =
            (field(0)?, field(1)?, field(2)?)
        else {
            return None;
        };
        Some(Self {
            port: u16::try_from(*port).ok().filter(|port| *port != 0)?,
            session: session.as_slice().try_into().ok()?,
            key: key.as_slice().try_into().ok()?,
        })
    }
}

/// Who seals a packet. Each side has a key of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Player,
    Node,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A packet of the game.
    Game = 1,
    /// Keeps the way open while the game is silent. The node returns it.
    Alive = 2,
    /// The node has ended the session.
    Closed = 3,
}

impl Kind {
    fn read(byte: u8) -> Option<Self> {
        [Self::Game, Self::Alive, Self::Closed]
            .into_iter()
            .find(|kind| *kind as u8 == byte)
    }
}

fn side_key(key: &[u8; 32], side: Side) -> LessSafeKey {
    let label: &[u8] = match side {
        Side::Player => b"crustline/v0/door/player\0",
        Side::Node => b"crustline/v0/door/node\0",
    };
    let key = Sha256::digest([label, key].concat());
    let key = UnboundKey::new(&AES_256_GCM, &key).expect("the key has the right length");
    LessSafeKey::new(key)
}

fn nonce(number: [u8; 8]) -> Nonce {
    let mut nonce = [0; 12];
    nonce[4..].copy_from_slice(&number);
    Nonce::assume_unique_for_key(nonce)
}

/// Seals the packets of one side.
pub struct Sealer {
    key: LessSafeKey,
    session: SessionId,
    next: AtomicU64,
}

impl Sealer {
    /// No two sealers of the same side and session may have the same `start`,
    /// because a number must never be used twice with one key.
    pub fn new(key: &[u8; 32], side: Side, session: SessionId, start: u32) -> Self {
        Self {
            key: side_key(key, side),
            session,
            next: AtomicU64::new(u64::from(start) << NUMBERS_PER_START),
        }
    }

    pub fn session(&self) -> SessionId {
        self.session
    }

    /// Replaces what is in `packet`.
    pub fn seal(&self, kind: Kind, content: &[u8], packet: &mut Vec<u8>) {
        let number = self.next.fetch_add(1, Ordering::Relaxed).to_be_bytes();
        packet.clear();
        packet.push(kind as u8);
        packet.extend(self.session);
        packet.extend(number);
        packet.extend(content);
        let (header, content) = packet.split_at_mut(HEADER);
        let tag = self
            .key
            .seal_in_place_separate_tag(nonce(number), Aad::from(&*header), content)
            .expect("a packet is never too long");
        packet.extend(tag.as_ref());
    }
}

/// Opens the packets of the other side.
pub struct Opener {
    key: LessSafeKey,
    session: SessionId,
    /// One more than the highest number so far.
    end: u64,
    /// Which of the numbers before `end` have come, the latest in the lowest bit.
    seen: u128,
}

pub struct Opened<'a> {
    pub kind: Kind,
    pub content: &'a [u8],
    /// No later one has come before.
    pub is_latest: bool,
}

/// Which session a packet claims to belong to.
pub fn session_of(packet: &[u8]) -> Option<SessionId> {
    packet.get(1..7)?.try_into().ok()
}

impl Opener {
    /// Opens what `side` has sealed.
    pub fn new(key: &[u8; 32], side: Side, session: SessionId) -> Self {
        Self {
            key: side_key(key, side),
            session,
            end: 0,
            seen: 0,
        }
    }

    /// `None` if the packet is not from the other side or has come before.
    pub fn open<'a>(&mut self, packet: &'a mut [u8]) -> Option<Opened<'a>> {
        if packet.len() < OVERHEAD || session_of(packet) != Some(self.session) {
            return None;
        }
        let kind = Kind::read(packet[0])?;
        let (header, sealed) = packet.split_at_mut(HEADER);
        let number: [u8; 8] = header[7..].try_into().expect("the header has 8 more bytes");
        let nonce = nonce(number);
        let number = u64::from_be_bytes(number);
        let end = number.checked_add(1)?;
        if let Some(age) = self.end.checked_sub(end)
            && (age >= WINDOW || self.seen >> age & 1 == 1)
        {
            return None;
        }
        let content = self
            .key
            .open_in_place(nonce, Aad::from(&*header), sealed)
            .ok()?;
        // Only now, because anybody can write a number.
        let is_latest = end > self.end;
        if is_latest {
            let shift = u32::try_from(end - self.end).unwrap_or(u32::MAX);
            self.seen = self.seen.checked_shl(shift).unwrap_or(0) | 1;
            self.end = end;
        } else {
            self.seen |= 1 << (self.end - end);
        }
        Some(Opened {
            kind,
            content,
            is_latest,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [7; 32];
    const SESSION: SessionId = [1, 2, 3, 4, 5, 6];

    fn seal(sealer: &Sealer, content: &[u8]) -> Vec<u8> {
        let mut packet = Vec::new();
        sealer.seal(Kind::Game, content, &mut packet);
        packet
    }

    fn open(opener: &mut Opener, packet: &[u8]) -> Option<(Vec<u8>, bool)> {
        let mut packet = packet.to_vec();
        let opened = opener.open(&mut packet)?;
        assert_eq!(opened.kind, Kind::Game);
        Some((opened.content.into(), opened.is_latest))
    }

    #[test]
    fn the_smallest_packet_of_quic_fits_into_ipv6() {
        let sealer = Sealer::new(&KEY, Side::Player, SESSION, 0);
        assert_eq!(seal(&sealer, &[0; 1200]).len(), 1200 + OVERHEAD);
        const { assert!(40 + 8 + 1200 + OVERHEAD <= 1280) };
    }

    #[test]
    fn each_packet_is_accepted_once_in_any_order() {
        let sealer = Sealer::new(&KEY, Side::Player, SESSION, 0);
        let mut opener = Opener::new(&KEY, Side::Player, SESSION);
        let packets: Vec<_> = (0..200u8).map(|n| seal(&sealer, &[n])).collect();
        assert_eq!(open(&mut opener, &packets[1]), Some((vec![1], true)));
        assert_eq!(open(&mut opener, &packets[0]), Some((vec![0], false)));
        assert_eq!(open(&mut opener, &packets[0]), None);
        assert_eq!(open(&mut opener, &packets[1]), None);
        assert_eq!(open(&mut opener, &packets[199]), Some((vec![199], true)));
        // The oldest one that is still known, and the one before it.
        assert_eq!(open(&mut opener, &packets[72]), Some((vec![72], false)));
        assert_eq!(open(&mut opener, &packets[72]), None);
        assert_eq!(open(&mut opener, &packets[71]), None);
        // After a restart of the other side.
        let sealer = Sealer::new(&KEY, Side::Player, SESSION, 1);
        assert!(open(&mut opener, &seal(&sealer, b"")).is_some());
        assert_eq!(open(&mut opener, &packets[198]), None);
    }

    #[test]
    fn a_changed_or_foreign_packet_is_refused() {
        let sealer = Sealer::new(&KEY, Side::Player, SESSION, 0);
        let good = seal(&sealer, b"hello");
        assert!(!good.windows(5).any(|part| part == b"hello"));
        let mut opener = Opener::new(&KEY, Side::Player, SESSION);
        for position in 0..good.len() {
            let mut bad = good.clone();
            bad[position] ^= 1;
            assert_eq!(open(&mut opener, &bad), None, "byte {position}");
        }
        for length in 0..good.len() {
            assert_eq!(open(&mut opener, &good[..length]), None);
        }
        // A packet does not count for the side that has sent it.
        assert_eq!(
            open(&mut Opener::new(&KEY, Side::Node, SESSION), &good),
            None
        );
        assert_eq!(
            open(&mut Opener::new(&[8; 32], Side::Player, SESSION), &good),
            None
        );
        assert!(open(&mut opener, &good).is_some());
    }

    #[test]
    fn a_pass_is_read_as_written() {
        let pass = Pass {
            port: 7446,
            session: SESSION,
            key: KEY,
        };
        assert_eq!(Pass::from_value(&pass.to_value()), Some(pass.clone()));
        let without_port = Pass { port: 0, ..pass };
        assert_eq!(Pass::from_value(&without_port.to_value()), None);
        assert_eq!(Pass::from_value(&Value::Null), None);
        // The key does not end up in a log.
        assert!(!format!("{without_port:?}").contains("7, 7"));
    }
}
