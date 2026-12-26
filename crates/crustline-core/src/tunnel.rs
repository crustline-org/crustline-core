//! How a server proves to a relay who it is.
//!
//! Provisional until the specification of the tunnel is written. It follows
//! section 5.4 of the architecture plan.

use ed25519_dalek::{Signer as _, SigningKey};
use sha2::{Digest, Sha256};

use crate::cbor::{self, Value};
use crate::record::{Network, SubjectId};
use crate::signature;

const LABEL: &[u8] = b"crustline/v1/tunnel\0";

/// What the server signs with its working key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrival {
    pub network: Network,
    pub server: SubjectId,
    /// Known only to the two ends of the encrypted connection, so the proof
    /// cannot be repeated or passed on.
    pub binding: [u8; 32],
}

impl Arrival {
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
            (2, Value::Bytes(self.binding.into())),
        ]));
        [LABEL, &Sha256::digest(payload)].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proof_fits_only_its_own_connection() {
        let arrival = Arrival {
            network: Network([1; 8]),
            server: SubjectId([2; 32]),
            binding: [3; 32],
        };
        let key = SigningKey::from_bytes(&[5; 32]);
        let public = key.verifying_key().to_bytes();
        let signature = arrival.sign(&key);
        assert!(arrival.is_signed_by(&public, &signature));
        let changes: [fn(&mut Arrival); 3] = [
            |arrival| arrival.network.0[0] ^= 1,
            |arrival| arrival.server.0[0] ^= 1,
            |arrival| arrival.binding[0] ^= 1,
        ];
        for change in changes {
            let mut other = arrival.clone();
            change(&mut other);
            assert!(!other.is_signed_by(&public, &signature));
        }
    }
}
