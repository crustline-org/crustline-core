//! What a node and a player sign when the player signs in.
//!
//! Provisional until the specification of the sign-in is written. It follows
//! sections 3.9, 6.2 and 6.8 of the architecture plan:
//!
//! 1. The player sends a random number.
//! 2. The node answers with its own random number and signs both, together
//!    with the key of the TLS certificate. Now the player knows that the
//!    connection ends at this server.
//! 3. The player signs the same values with a key that only this server sees.
//!
//! Neither signature is valid for another server, connection or attempt.
//!
//! The same exchange also works inside an encrypted connection of a game, see
//! [`Place::Game`]. Its signatures are of no use at the node, and the other way
//! round.

use ed25519_dalek::{Signer as _, SigningKey};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::Code;
use crate::cbor::{self, Value};
use crate::identity::{ENDPOINT, NODE_SLOT};
use crate::phrase::Entropy;
use crate::record::{Network, SubjectId};
use crate::signature;
use crate::verifier::Verifier;

const NODE_LABEL: &[u8] = b"crustline/v1/endpoint\0";
const PLAYER_LABEL: &[u8] = b"crustline/v1/join\0";
const GAME_SERVER_LABEL: &[u8] = b"crustline/v1/game-endpoint\0";
const GAME_PLAYER_LABEL: &[u8] = b"crustline/v1/game-join\0";
const GAME_CHANNEL_LABEL: &[u8] = b"crustline/v1/game-channel\0";
const DEVICE_LABEL: &[u8] = b"crustline/v1/device-join\0";
const GAME_DEVICE_LABEL: &[u8] = b"crustline/v1/game-device-join\0";
const PLAYER_KEY_LABEL: &[u8] = b"crustline/pid/v1";

/// Which connection a sign-in belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The one between the player's program and the node.
    Node,
    /// The one between the game and the game server.
    Game,
}

/// Names the connection of a game. `binding` is a secret that only the two ends
/// of it can compute, such as keying material that TLS exports (RFC 5705).
pub fn game_channel(binding: &[u8]) -> [u8; 32] {
    Sha256::digest([GAME_CHANNEL_LABEL, binding].concat()).into()
}

/// One attempt to sign in, as both sides see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    pub place: Place,
    pub network: Network,
    pub server: SubjectId,
    pub client_nonce: [u8; 32],
    pub server_nonce: [u8; 32],
    /// Names the connection. Each side takes it from its own end. For the
    /// node, it is SHA-256 of the public key in its certificate, in the form of
    /// a `SubjectPublicKeyInfo`. For a game, see [`game_channel`].
    pub channel: [u8; 32],
    /// When the node forgets the attempt, in Unix milliseconds.
    pub expires: u64,
}

impl Attempt {
    pub fn sign_as_node(&self, key: &SigningKey) -> [u8; 64] {
        key.sign(&self.message(None)).to_bytes()
    }

    pub fn is_signed_by_node(&self, key: &[u8; 32], signature: &[u8; 64]) -> bool {
        signature::verify(key, &self.message(None), signature)
    }

    pub fn sign_as_player(&self, key: &SigningKey) -> [u8; 64] {
        let player = key.verifying_key().to_bytes();
        key.sign(&self.message(Some(&player))).to_bytes()
    }

    pub fn is_signed_by_player(&self, player: &[u8; 32], signature: &[u8; 64]) -> bool {
        signature::verify(player, &self.message(Some(player)), signature)
    }

    /// What the chip of the player's computer signs on a server that checks
    /// devices. It names the player, so the signature is of no use to another
    /// player on the same computer, and the attempt, so it cannot be repeated.
    pub fn device_message(&self, player: &[u8; 32]) -> Vec<u8> {
        let label = match self.place {
            Place::Node => DEVICE_LABEL,
            Place::Game => GAME_DEVICE_LABEL,
        };
        self.labelled(label, Some(player))
    }

    /// What the player signs, or the server if there is no player.
    fn message(&self, player: Option<&[u8; 32]>) -> Vec<u8> {
        let label = match (self.place, player) {
            (Place::Node, None) => NODE_LABEL,
            (Place::Node, Some(_)) => PLAYER_LABEL,
            (Place::Game, None) => GAME_SERVER_LABEL,
            (Place::Game, Some(_)) => GAME_PLAYER_LABEL,
        };
        self.labelled(label, player)
    }

    fn labelled(&self, label: &[u8], player: Option<&[u8; 32]>) -> Vec<u8> {
        let bytes = |bytes: &[u8]| Value::Bytes(bytes.to_vec());
        let payload = cbor::encode(&Value::fields([
            (0, bytes(&self.network.0)),
            (1, bytes(&self.server.0)),
            (2, bytes(&self.client_nonce)),
            (3, bytes(&self.server_nonce)),
            (4, bytes(&self.channel)),
            (5, Value::Uint(self.expires)),
            (6, player.map_or(Value::Null, |player| bytes(player))),
        ]));
        [label, &Sha256::digest(payload)].concat()
    }
}

/// By what the game of the player recognizes the game server, if the game has an
/// encrypted connection of its own. The node hands it out over the connection
/// that it has proven to be its own, so nobody else can exchange it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameCertificate {
    /// A certificate as in RFC 5280, in DER.
    pub certificate: Vec<u8>,
    /// The name in it. Nobody looks it up, so it can be any.
    pub name: String,
}

impl GameCertificate {
    pub const MAX_CERTIFICATE: usize = 16 * 1024;
    /// The longest name of a host.
    pub const MAX_NAME: usize = 253;

    /// Whether the sizes and the signs are possible. The rest is up to the game.
    pub fn is_plausible(&self) -> bool {
        let is_sign = |c: u8| c.is_ascii_alphanumeric() || b".-_:".contains(&c);
        // A sequence that is longer than 127 bytes, as every certificate is.
        matches!(self.certificate[..], [0x30, 0x81 | 0x82, ..])
            && self.certificate.len() <= Self::MAX_CERTIFICATE
            && (1..=Self::MAX_NAME).contains(&self.name.len())
            && self.name.bytes().all(is_sign)
    }

    pub fn to_value(&self) -> Value {
        Value::fields([
            (0, Value::Bytes(self.certificate.clone())),
            (1, Value::text(&self.name)),
        ])
    }

    /// Unknown fields are ignored.
    pub fn from_value(value: Value) -> Option<Self> {
        let Value::Map(fields) = value else {
            return None;
        };
        let (mut certificate, mut name) = (None, None);
        for (key, value) in fields {
            match (key, value) {
                (Value::Uint(0), Value::Bytes(bytes)) => certificate = Some(bytes),
                (Value::Uint(1), Value::Text(text)) => name = Some(text),
                _ => {}
            }
        }
        let read = Self {
            certificate: certificate?,
            name: name?,
        };
        read.is_plausible().then_some(read)
    }
}

/// Finds the key with which a server has to sign an attempt, from the identity
/// records that it has `shown`. A dispute or a newer key among the records
/// `known` before makes the records of the server invalid.
pub fn server_key(
    network: Network,
    server: SubjectId,
    known: &[Vec<u8>],
    shown: &[Vec<u8>],
    now: u64,
) -> Result<[u8; 32], Code> {
    let mut verifier = Verifier::new(network);
    for wire in known {
        // Records known before may have expired since.
        let _ = verifier.process(wire, now);
    }
    for wire in shown {
        verifier.process(wire, now)?;
    }
    let identity = verifier.identity(server).ok_or(Code::BadChain)?;
    identity.working_key(NODE_SLOT, ENDPOINT, now).copied()
}

/// Derives the key of a player for one server. Servers cannot tell that two
/// of these keys belong to the same player.
pub fn player_key(secret: &Entropy, server: SubjectId) -> SigningKey {
    let info = [PLAYER_KEY_LABEL, &server.0].concat();
    let mut seed = Zeroizing::new([0; 32]);
    Hkdf::<Sha256>::new(None, secret.as_bytes())
        .expand(&info, seed.as_mut_slice())
        .expect("32 bytes is a permitted length");
    SigningKey::from_bytes(&seed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt() -> Attempt {
        Attempt {
            place: Place::Node,
            network: Network([1; 8]),
            server: SubjectId([2; 32]),
            client_nonce: [3; 32],
            server_nonce: [4; 32],
            channel: [5; 32],
            expires: 6,
        }
    }

    #[test]
    fn a_signature_fits_only_its_own_attempt() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let public = key.verifying_key().to_bytes();
        let node = attempt().sign_as_node(&key);
        let player = attempt().sign_as_player(&key);
        assert!(attempt().is_signed_by_node(&public, &node));
        assert!(attempt().is_signed_by_player(&public, &player));
        assert!(!attempt().is_signed_by_node(&public, &player));
        assert!(!attempt().is_signed_by_player(&public, &node));
        let changes: [fn(&mut Attempt); 7] = [
            |attempt| attempt.place = Place::Game,
            |attempt| attempt.network.0[0] ^= 1,
            |attempt| attempt.server.0[0] ^= 1,
            |attempt| attempt.client_nonce[0] ^= 1,
            |attempt| attempt.server_nonce[0] ^= 1,
            |attempt| attempt.channel[0] ^= 1,
            |attempt| attempt.expires += 1,
        ];
        for change in changes {
            let mut other = attempt();
            change(&mut other);
            assert!(!other.is_signed_by_node(&public, &node));
            assert!(!other.is_signed_by_player(&public, &player));
        }
    }

    #[test]
    fn a_certificate_of_a_game_is_read_only_if_it_can_be_one() {
        let good = GameCertificate {
            certificate: vec![0x30, 0x82, 0, 0],
            name: "my-server".into(),
        };
        assert_eq!(
            GameCertificate::from_value(good.to_value()),
            Some(good.clone())
        );
        let changes: [fn(&mut GameCertificate); 5] = [
            |it| it.certificate = b"-----BEGIN".to_vec(),
            |it| it.certificate.resize(16 * 1024 + 1, 0),
            |it| it.name.clear(),
            |it| it.name = "a".repeat(254),
            |it| it.name = "a b".into(),
        ];
        for change in changes {
            let mut bad = good.clone();
            change(&mut bad);
            assert_eq!(GameCertificate::from_value(bad.to_value()), None);
        }
        assert_eq!(GameCertificate::from_value(Value::Null), None);
    }

    #[test]
    fn each_server_sees_another_player_key() {
        let key = |secret, server| {
            player_key(&Entropy::new([secret; 32]), SubjectId([server; 32])).to_bytes()
        };
        assert_eq!(key(1, 1), key(1, 1));
        assert_ne!(key(1, 1), key(1, 2));
        assert_ne!(key(1, 1), key(2, 1));
    }
}
