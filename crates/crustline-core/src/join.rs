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

use ed25519_dalek::{Signer as _, SigningKey};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::cbor::{self, Value};
use crate::phrase::Entropy;
use crate::record::{Network, SubjectId};
use crate::signature;

const NODE_LABEL: &[u8] = b"crustline/v1/endpoint\0";
const PLAYER_LABEL: &[u8] = b"crustline/v1/join\0";
const PLAYER_KEY_LABEL: &[u8] = b"crustline/pid/v1";

/// One attempt to sign in, as both sides see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    pub network: Network,
    pub server: SubjectId,
    pub client_nonce: [u8; 32],
    pub server_nonce: [u8; 32],
    /// SHA-256 of the public key in the certificate of the node, in the form
    /// of a `SubjectPublicKeyInfo`. Each side takes it from its own end of
    /// the connection.
    pub channel: [u8; 32],
    /// When the node forgets the attempt, in Unix milliseconds.
    pub expires: u64,
}

impl Attempt {
    pub fn sign_as_node(&self, key: &SigningKey) -> [u8; 64] {
        key.sign(&self.message(NODE_LABEL, None)).to_bytes()
    }

    pub fn is_signed_by_node(&self, key: &[u8; 32], signature: &[u8; 64]) -> bool {
        signature::verify(key, &self.message(NODE_LABEL, None), signature)
    }

    pub fn sign_as_player(&self, key: &SigningKey) -> [u8; 64] {
        let player = key.verifying_key().to_bytes();
        key.sign(&self.message(PLAYER_LABEL, Some(&player)))
            .to_bytes()
    }

    pub fn is_signed_by_player(&self, player: &[u8; 32], signature: &[u8; 64]) -> bool {
        signature::verify(player, &self.message(PLAYER_LABEL, Some(player)), signature)
    }

    fn message(&self, label: &[u8], player: Option<&[u8; 32]>) -> Vec<u8> {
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
        let changes: [fn(&mut Attempt); 6] = [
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
    fn each_server_sees_another_player_key() {
        let key = |secret, server| {
            player_key(&Entropy::new([secret; 32]), SubjectId([server; 32])).to_bytes()
        };
        assert_eq!(key(1, 1), key(1, 1));
        assert_ne!(key(1, 1), key(1, 2));
        assert_ne!(key(1, 1), key(2, 1));
    }
}
