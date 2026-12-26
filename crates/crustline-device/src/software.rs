//! A software stand-in for a TPM 2.0 chip, for tests.
//!
//! [`Chip`] does what a chip does for the three commands the device check
//! relies on: it unwraps a credential (`TPM2_ActivateCredential`), certifies
//! a key (`TPM2_Certify`) and signs. It is written from the specification and
//! shares no code with the verifier, so a test that passes shows that the
//! verifier and a chip following the specification agree. Its keys are
//! ordinary software keys and prove nothing about a computer.
//!
//! Only with the feature `software-chip`. A node never enables it.

use aes::Aes128;
use cfb_mode::cipher::KeyIvInit;
use getrandom::SysRng;
use hmac::{Hmac, KeyInit, Mac};
use rsa::traits::PublicKeyParts;
use rsa::{Oaep, Pkcs1v15Sign, PrivateKey};
use sha2::{Digest, Sha256};

use crate::{Challenge, EndorsementKey};

/// Attributes of an attestation key: made by the chip, never exported,
/// restricted, signing.
pub const ATTESTATION_ATTRIBUTES: u32 = 0x0005_0072;
/// Attributes of a login key: made by the chip, never exported, signing.
pub const LOGIN_ATTRIBUTES: u32 = 0x0004_0072;

/// A fresh RSA 2048 key.
///
/// # Panics
///
/// If the system has no random numbers.
#[must_use]
pub fn new_key() -> PrivateKey {
    PrivateKey::new(&mut SysRng, 2048).expect("key generation")
}

/// `TPMT_PUBLIC` of an RSA signing key. `scheme` is the hash of RSASSA, or
/// `None` for a key without a fixed scheme.
#[must_use]
pub fn public_area(key: &PrivateKey, attributes: u32, scheme: Option<u16>) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0x0001u16.to_be_bytes()); // RSA
    out.extend_from_slice(&0x000Bu16.to_be_bytes()); // SHA-256 names
    out.extend_from_slice(&attributes.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes()); // no policy
    out.extend_from_slice(&0x0010u16.to_be_bytes()); // no symmetric algorithm
    match scheme {
        Some(hash) => {
            out.extend_from_slice(&0x0014u16.to_be_bytes()); // RSASSA
            out.extend_from_slice(&hash.to_be_bytes());
        }
        None => out.extend_from_slice(&0x0010u16.to_be_bytes()),
    }
    out.extend_from_slice(&2048u16.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes()); // default exponent
    let modulus = key.n().to_be_bytes();
    out.extend_from_slice(&u16::try_from(modulus.len()).unwrap().to_be_bytes());
    out.extend_from_slice(&modulus);
    out
}

/// The name of a key with this public area.
#[must_use]
pub fn name_of(public: &[u8]) -> Vec<u8> {
    let mut name = vec![0x00, 0x0B];
    name.extend_from_slice(&Sha256::digest(public));
    name
}

fn kdf_a(key: &[u8], label: &[u8], context: &[u8], bits: u32) -> Vec<u8> {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key).unwrap();
    mac.update(&1u32.to_be_bytes());
    mac.update(label);
    mac.update(&[0]);
    mac.update(context);
    mac.update(&bits.to_be_bytes());
    mac.finalize().into_bytes()[..(bits / 8) as usize].to_vec()
}

fn sized(bytes: &[u8]) -> (&[u8], &[u8]) {
    let len = usize::from(u16::from_be_bytes([bytes[0], bytes[1]]));
    bytes[2..].split_at(len)
}

/// RSASSA-PKCS1-v1_5 with SHA-256.
///
/// # Panics
///
/// Never for the keys of this module.
#[must_use]
pub fn sign(key: &PrivateKey, message: &[u8]) -> Vec<u8> {
    key.sign(Pkcs1v15Sign::new::<Sha256>(), &Sha256::digest(message))
        .unwrap()
}

/// The three keys of a chip: the endorsement key, one attestation key and
/// one login key.
pub struct Chip {
    pub endorsement: PrivateKey,
    pub attestation: PrivateKey,
    pub login: PrivateKey,
}

impl Default for Chip {
    fn default() -> Self {
        Self::new()
    }
}

impl Chip {
    /// A chip with fresh keys, which no manufacturer has certified.
    #[must_use]
    pub fn new() -> Self {
        Self::with_endorsement_key(new_key())
    }

    /// A chip around an endorsement key that already has a certificate.
    #[must_use]
    pub fn with_endorsement_key(endorsement: PrivateKey) -> Self {
        Self {
            endorsement,
            attestation: new_key(),
            login: new_key(),
        }
    }

    /// As [`Self::with_endorsement_key`], from a PKCS#1 private key in DER
    /// form. `None` if it is not one.
    #[must_use]
    pub fn with_endorsement_key_der(pkcs1: &[u8]) -> Option<Self> {
        use rsa::pkcs1::DecodeRsaPrivateKey as _;
        PrivateKey::from_pkcs1_der(pkcs1)
            .ok()
            .map(Self::with_endorsement_key)
    }

    /// The public half of the endorsement key.
    ///
    /// # Panics
    ///
    /// Never: the key is RSA 2048.
    #[must_use]
    pub fn endorsement_key(&self) -> EndorsementKey {
        EndorsementKey::from_rsa(&self.endorsement.n().to_be_bytes(), 65_537).unwrap()
    }

    /// `TPMT_PUBLIC` of the attestation key.
    #[must_use]
    pub fn attestation_public(&self) -> Vec<u8> {
        public_area(&self.attestation, ATTESTATION_ATTRIBUTES, Some(0x000B))
    }

    /// `TPMT_PUBLIC` of the login key.
    #[must_use]
    pub fn login_public(&self) -> Vec<u8> {
        public_area(&self.login, LOGIN_ATTRIBUTES, None)
    }

    /// `TPM2_ActivateCredential` for the key named `name`. `None` is the
    /// chip's refusal.
    #[must_use]
    pub fn activate(&self, name: &[u8], challenge: &Challenge) -> Option<Vec<u8>> {
        let (encrypted_seed, rest) = sized(&challenge.encrypted_secret);
        assert!(rest.is_empty());
        let seed = self
            .endorsement
            .decrypt(
                Oaep::<Sha256>::new_with_label(&b"IDENTITY\0"[..]),
                encrypted_seed,
            )
            .ok()?;

        let (body, rest) = sized(&challenge.id_object);
        assert!(rest.is_empty());
        let (integrity, encrypted) = sized(body);

        let mut mac =
            <Hmac<Sha256> as KeyInit>::new_from_slice(&kdf_a(&seed, b"INTEGRITY", &[], 256))
                .unwrap();
        mac.update(encrypted);
        mac.update(name);
        mac.verify_slice(integrity).ok()?;

        let storage_key: [u8; 16] = kdf_a(&seed, b"STORAGE", name, 128).try_into().unwrap();
        let mut plain = encrypted.to_vec();
        cfb_mode::Decryptor::<Aes128>::new(&storage_key.into(), &[0u8; 16].into())
            .decrypt(&mut plain);
        let (secret, rest) = sized(&plain);
        assert!(rest.is_empty());
        Some(secret.to_vec())
    }

    /// `TPM2_Certify`: the attestation key states that `certified` is a key
    /// of this chip.
    #[must_use]
    pub fn certify(&self, certified: &[u8], nonce: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let statement = statement(0xFF54_4347, 0x8017, nonce, &name_of(certified));
        let signature = sign(&self.attestation, &statement);
        (statement, signature)
    }
}

/// `TPMS_ATTEST` with a certification body.
///
/// # Panics
///
/// If a value is longer than 65535 bytes.
#[must_use]
pub fn statement(magic: u32, kind: u16, nonce: &[u8], certified_name: &[u8]) -> Vec<u8> {
    let push = |out: &mut Vec<u8>, bytes: &[u8]| {
        out.extend_from_slice(&u16::try_from(bytes.len()).unwrap().to_be_bytes());
        out.extend_from_slice(bytes);
    };
    let mut out = Vec::new();
    out.extend_from_slice(&magic.to_be_bytes());
    out.extend_from_slice(&kind.to_be_bytes());
    push(&mut out, &[0x00, 0x0B, 1, 2, 3]); // qualified signer
    push(&mut out, nonce);
    out.extend_from_slice(&[0u8; 8 + 4 + 4 + 1 + 8]); // clock and firmware
    push(&mut out, certified_name);
    push(&mut out, &[0x00, 0x0B, 4, 5, 6]); // qualified name
    out
}
