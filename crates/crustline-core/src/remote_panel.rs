//! How a server proves to a panel on another machine which server it is.
//!
//! Provisional. The connection is ordinary HTTPS, so the panel proves itself
//! with the certificate of its domain, and only the server has to sign.

use ed25519_dalek::{Signer as _, SigningKey};
use sha2::{Digest, Sha256};

use crate::cbor::{self, Value};
use crate::record::{Network, SubjectId};
use crate::signature;

const LABEL: &[u8] = b"crustline/v1/remote-panel\0";

/// What the server signs with its working key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opening {
    pub network: Network,
    pub server: SubjectId,
    /// Random, chosen by the panel, so that a proof cannot be repeated.
    pub nonce: [u8; 32],
    /// The origin of the panel, such as `https://panel.example`, so that one
    /// panel cannot pass the proof on to another.
    pub panel: String,
}

impl Opening {
    pub fn sign(&self, key: &SigningKey) -> [u8; 64] {
        key.sign(&self.message()).to_bytes()
    }

    pub fn is_signed_by(&self, key: &[u8; 32], signature: &[u8; 64]) -> bool {
        signature::verify(key, &self.message(), signature)
    }

    fn message(&self) -> Vec<u8> {
        let payload = cbor::encode(&Value::fields([
            (0, Value::Bytes(self.network.0.into())),
            (1, Value::Bytes(self.server.0.into())),
            (2, Value::Bytes(self.nonce.into())),
            (3, Value::Text(self.panel.clone())),
        ]));
        [LABEL, &Sha256::digest(payload)].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proof_fits_only_one_server_and_one_panel() {
        let opening = Opening {
            network: Network([1; 8]),
            server: SubjectId([2; 32]),
            nonce: [3; 32],
            panel: "https://panel.example".into(),
        };
        let key = SigningKey::from_bytes(&[5; 32]);
        let public = key.verifying_key().to_bytes();
        let signature = opening.sign(&key);
        assert!(opening.is_signed_by(&public, &signature));
        let changes: [fn(&mut Opening); 4] = [
            |opening| opening.network.0[0] ^= 1,
            |opening| opening.server.0[0] ^= 1,
            |opening| opening.nonce[0] ^= 1,
            |opening| opening.panel.push('x'),
        ];
        for change in changes {
            let mut other = opening.clone();
            change(&mut other);
            assert!(!other.is_signed_by(&public, &signature));
        }
    }
}
