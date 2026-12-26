//! The public area of a TPM key (`TPMT_PUBLIC`) and its name.

use sha2::{Digest, Sha256};

use crate::Error;
use crate::wire::Reader;

pub(crate) const ALG_RSA: u16 = 0x0001;
pub(crate) const ALG_SHA256: u16 = 0x000B;
pub(crate) const ALG_NULL: u16 = 0x0010;
pub(crate) const ALG_RSASSA: u16 = 0x0014;

const FIXED_TPM: u32 = 1 << 1;
const FIXED_PARENT: u32 = 1 << 4;
const SENSITIVE_DATA_ORIGIN: u32 = 1 << 5;
const RESTRICTED: u32 = 1 << 16;
const DECRYPT: u32 = 1 << 17;
const SIGN: u32 = 1 << 18;

/// The chip created the key itself and will never export it.
const BOUND_TO_CHIP: u32 = FIXED_TPM | FIXED_PARENT | SENSITIVE_DATA_ORIGIN;

/// What a key is allowed to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRole {
    /// An attestation key: signs only statements the chip built itself.
    Attestation,
    /// A login key: signs data given to it, here the login transcript.
    Login,
}

/// A parsed `TPMT_PUBLIC` of an RSA signing key.
///
/// Only RSA keys of 2048 bits or more with SHA-256 names are accepted. That
/// is what was confirmed on real hardware; other key types can be added
/// without changing the callers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicArea {
    raw: Vec<u8>,
    attributes: u32,
    modulus: Vec<u8>,
    exponent: u32,
}

impl PublicArea {
    /// Parses a `TPMT_PUBLIC` and checks that the key fits `role`.
    ///
    /// # Errors
    ///
    /// Fails when the bytes are not a complete public area, the algorithms
    /// are not accepted, or the key's attributes let it leave the chip or do
    /// more than `role` allows.
    pub fn parse(bytes: &[u8], role: KeyRole) -> Result<Self, Error> {
        let mut r = Reader::new(bytes);
        if r.u16()? != ALG_RSA || r.u16()? != ALG_SHA256 {
            return Err(Error::UnsupportedAlgorithm);
        }
        let attributes = r.u32()?;
        let _auth_policy = r.sized()?;
        // A signing key has no symmetric algorithm.
        if r.u16()? != ALG_NULL {
            return Err(Error::UnsupportedAlgorithm);
        }
        let scheme = r.u16()?;
        let scheme_hash = if scheme == ALG_NULL {
            None
        } else {
            Some(r.u16()?)
        };
        let key_bits = r.u16()?;
        let exponent = match r.u32()? {
            0 => 65_537,
            e => e,
        };
        let modulus = r.sized()?.to_vec();
        r.finish()?;

        if key_bits < 2048 || modulus.len() * 8 != usize::from(key_bits) {
            return Err(Error::UnsupportedAlgorithm);
        }
        if attributes & BOUND_TO_CHIP != BOUND_TO_CHIP
            || attributes & SIGN == 0
            || attributes & DECRYPT != 0
        {
            return Err(Error::WeakKey);
        }
        let restricted = attributes & RESTRICTED != 0;
        match role {
            // A restricted key refuses to sign data that imitates a statement
            // of the chip. Without the restriction a certification could be
            // forged with the key itself.
            KeyRole::Attestation => {
                if !restricted {
                    return Err(Error::WeakKey);
                }
                if (scheme, scheme_hash) != (ALG_RSASSA, Some(ALG_SHA256)) {
                    return Err(Error::UnsupportedAlgorithm);
                }
            }
            KeyRole::Login => {
                if restricted {
                    return Err(Error::WeakKey);
                }
                match (scheme, scheme_hash) {
                    (ALG_NULL, None) | (ALG_RSASSA, Some(ALG_SHA256)) => {}
                    _ => return Err(Error::UnsupportedAlgorithm),
                }
            }
        }
        Ok(Self {
            raw: bytes.to_vec(),
            attributes,
            modulus,
            exponent,
        })
    }

    /// The key's name: the hash algorithm, then the hash of the public area.
    ///
    /// The chip identifies a key by this value, so two keys with the same
    /// name are the same key with the same attributes.
    #[must_use]
    pub fn name(&self) -> Vec<u8> {
        let mut name = ALG_SHA256.to_be_bytes().to_vec();
        name.extend_from_slice(&Sha256::digest(&self.raw));
        name
    }

    /// The bytes this public area was parsed from.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.raw
    }

    /// The object attributes (`TPMA_OBJECT`).
    #[must_use]
    pub fn attributes(&self) -> u32 {
        self.attributes
    }

    pub(crate) fn modulus(&self) -> &[u8] {
        &self.modulus
    }

    pub(crate) fn exponent(&self) -> u32 {
        self.exponent
    }
}
