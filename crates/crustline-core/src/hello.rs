//! How a Hub proves that an encrypted connection ends at it.
//!
//! Provisional until the specification of the transport is written. It follows
//! section 3.9 of the architecture plan, which describes it for nodes.

use ed25519_dalek::{Signer as _, SigningKey};
use sha2::{Digest, Sha256};

use crate::cbor::{self, Value};
use crate::record::{Network, SubjectId};
use crate::signature;

const LABEL: &[u8] = b"crustline/v1/hello\0";

/// What the Hub signs with its working key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hello {
    pub network: Network,
    pub hub: SubjectId,
    /// Random, chosen by the other side, so that a proof cannot be repeated.
    pub nonce: [u8; 32],
    /// SHA-256 of the public key in the certificate, in the form of a
    /// `SubjectPublicKeyInfo`. Each side takes it from its own end of the
    /// connection, so a proof cannot be passed on.
    pub channel: [u8; 32],
}

impl Hello {
    pub fn sign(&self, key: &SigningKey) -> [u8; 64] {
        key.sign(&self.message()).to_bytes()
    }

    pub fn is_signed_by(&self, key: &[u8; 32], signature: &[u8; 64]) -> bool {
        signature::verify(key, &self.message(), signature)
    }

    fn message(&self) -> Vec<u8> {
        let payload = cbor::encode(&Value::fields([
            (0, Value::Bytes(self.network.0.into())),
            (1, Value::Bytes(self.hub.0.into())),
            (2, Value::Bytes(self.nonce.into())),
            (3, Value::Bytes(self.channel.into())),
        ]));
        [LABEL, &Sha256::digest(payload)].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proof_fits_only_its_own_connection() {
        let hello = Hello {
            network: Network([1; 8]),
            hub: SubjectId([2; 32]),
            nonce: [3; 32],
            channel: [4; 32],
        };
        let key = SigningKey::from_bytes(&[5; 32]);
        let public = key.verifying_key().to_bytes();
        let signature = hello.sign(&key);
        assert!(hello.is_signed_by(&public, &signature));
        let changes: [fn(&mut Hello); 4] = [
            |hello| hello.network.0[0] ^= 1,
            |hello| hello.hub.0[0] ^= 1,
            |hello| hello.nonce[0] ^= 1,
            |hello| hello.channel[0] ^= 1,
        ];
        for change in changes {
            let mut other = hello.clone();
            change(&mut other);
            assert!(!other.is_signed_by(&public, &signature));
        }
    }
}
