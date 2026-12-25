//! Public keys and the strict Ed25519 rule of CRUST-1, section 4.

use ed25519_dalek::{Signature, VerifyingKey};

const ED25519: u8 = 1;

/// Checks a signature. Batch verification is deliberately not offered,
/// because it can give a different answer.
pub fn verify(key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
    let Ok(key) = VerifyingKey::from_bytes(key) else {
        return false;
    };
    // `verify_strict` checks everything except the encoding of the key.
    key.to_edwards().compress().as_bytes() == key.as_bytes()
        && key
            .verify_strict(message, &Signature::from_bytes(signature))
            .is_ok()
}

/// A public key with its algorithm byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicKey(Vec<u8>);

impl PublicKey {
    pub fn ed25519(key: &VerifyingKey) -> Self {
        Self([&[ED25519], key.as_bytes().as_slice()].concat())
    }

    /// Accepts keys of unknown algorithms, whose length is not known.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let valid = match bytes {
            [ED25519, key @ ..] => key.len() == 32,
            _ => (2..=128).contains(&bytes.len()),
        };
        valid.then(|| Self(bytes.to_vec()))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// The Ed25519 key, or `None` if the algorithm is another one.
    pub(crate) fn as_ed25519(&self) -> Option<&[u8; 32]> {
        match self.0.split_first() {
            Some((&ED25519, key)) => key.try_into().ok(),
            _ => None,
        }
    }
}
