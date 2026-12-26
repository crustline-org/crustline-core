//! Wrapping a secret for one chip and one key: the verifier's side of
//! credential activation (TPM 2.0 specification, Part 1, "Credential
//! Protection"; the chip's side is `TPM2_ActivateCredential`).

use aes::Aes128;
use cfb_mode::cipher::KeyIvInit;
use hmac::{Hmac, KeyInit, Mac};
use rsa::rand_core::TryCryptoRng;
use rsa::{BoxedUint, Oaep, PublicKey};
use sha2::Sha256;

use crate::Error;
use crate::public::{KeyRole, PublicArea};
use crate::wire::push_sized;

/// The seed is as long as the output of the endorsement key's name hash.
const SEED_LEN: usize = 32;
/// The longest secret a chip returns: one SHA-256 digest.
const MAX_SECRET_LEN: usize = 32;

/// The public part of a chip's RSA endorsement key, as found in its
/// endorsement certificate.
///
/// This is the standard low-range endorsement key: RSA 2048 with SHA-256 and
/// AES-128 in CFB mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndorsementKey {
    key: PublicKey,
}

/// Names a chip for one server: `HMAC-SHA-256(salt, endorsement key)`.
///
/// The salt is a secret of the server. Two servers that keep only this value
/// cannot tell that they have seen the same computer, and the value does not
/// reveal the endorsement key.
#[must_use]
pub fn device_id(salt: &[u8; 32], endorsement_key: &EndorsementKey) -> [u8; 32] {
    use rsa::traits::PublicKeyParts as _;
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(salt).expect("HMAC accepts keys of any length");
    mac.update(b"crustline/v1/device\0");
    mac.update(&endorsement_key.key.n().to_be_bytes());
    mac.finalize().into_bytes().into()
}

impl EndorsementKey {
    /// Builds the key from its big-endian modulus and its public exponent.
    ///
    /// # Errors
    ///
    /// Fails when the modulus is not 2048 bits or the pair is not a valid RSA
    /// public key.
    pub fn from_rsa(modulus: &[u8], exponent: u32) -> Result<Self, Error> {
        if modulus.len() != 256 || modulus[0] & 0x80 == 0 {
            return Err(Error::BadEndorsementKey);
        }
        let n = BoxedUint::from_be_slice(modulus, 2048).map_err(|_| Error::BadEndorsementKey)?;
        let key =
            PublicKey::new(n, BoxedUint::from(exponent)).map_err(|_| Error::BadEndorsementKey)?;
        Ok(Self { key })
    }
}

/// A wrapped secret, ready to be sent to the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    /// `TPM2B_ID_OBJECT`: the integrity value and the encrypted secret.
    pub id_object: Vec<u8>,
    /// `TPM2B_ENCRYPTED_SECRET`: the seed, encrypted to the endorsement key.
    pub encrypted_secret: Vec<u8>,
}

/// Wraps `secret` so that only the chip holding `endorsement_key` can unwrap
/// it, and only while it also holds the attestation key `attestation_key`.
///
/// The node keeps `secret`, sends the [`Challenge`] and compares what the
/// client returns. A match proves that the attestation key lives in the chip
/// the endorsement certificate was issued for.
///
/// # Errors
///
/// Fails when `secret` is empty or longer than 32 bytes, when
/// `attestation_key` is not an attestation key, or when the random number
/// generator fails.
pub fn make_credential<R: TryCryptoRng + ?Sized>(
    rng: &mut R,
    endorsement_key: &EndorsementKey,
    attestation_key: &PublicArea,
    secret: &[u8],
) -> Result<Challenge, Error> {
    if secret.is_empty() || secret.len() > MAX_SECRET_LEN {
        return Err(Error::BadSecret);
    }
    // The caller parsed the key, but with which role is not visible here.
    PublicArea::parse(attestation_key.as_bytes(), KeyRole::Attestation)?;
    let name = attestation_key.name();

    let mut seed = [0u8; SEED_LEN];
    rng.try_fill_bytes(&mut seed)
        .map_err(|_| Error::BadEndorsementKey)?;
    let encrypted_seed = endorsement_key
        .key
        .encrypt(
            rng,
            Oaep::<Sha256>::new_with_label(&b"IDENTITY\0"[..]),
            &seed,
        )
        .map_err(|_| Error::BadEndorsementKey)?;

    let (id_object, encrypted_secret) = wrap(&seed, &encrypted_seed, &name, secret);
    Ok(Challenge {
        id_object,
        encrypted_secret,
    })
}

/// Everything after the seed is chosen. Split out so that tests can run it
/// with a fixed seed.
fn wrap(seed: &[u8], encrypted_seed: &[u8], name: &[u8], secret: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let storage_key: [u8; 16] = kdf_a(seed, b"STORAGE", name);
    let mut encrypted = Vec::with_capacity(2 + secret.len());
    push_sized(&mut encrypted, secret);
    cfb_mode::Encryptor::<Aes128>::new(&storage_key.into(), &[0u8; 16].into())
        .encrypt(&mut encrypted);

    let integrity_key: [u8; 32] = kdf_a(seed, b"INTEGRITY", &[]);
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&integrity_key)
        .expect("HMAC accepts keys of any length");
    mac.update(&encrypted);
    mac.update(name);
    let integrity = mac.finalize().into_bytes();

    let mut body = Vec::with_capacity(2 + integrity.len() + encrypted.len());
    push_sized(&mut body, &integrity);
    body.extend_from_slice(&encrypted);
    let mut id_object = Vec::with_capacity(2 + body.len());
    push_sized(&mut id_object, &body);

    let mut encrypted_secret = Vec::with_capacity(2 + encrypted_seed.len());
    push_sized(&mut encrypted_secret, encrypted_seed);
    (id_object, encrypted_secret)
}

/// `KDFa` with SHA-256 (TPM 2.0 specification, Part 1, 11.4.10.2), for
/// outputs of at most one digest.
pub(crate) fn kdf_a<const N: usize>(key: &[u8], label: &[u8], context: &[u8]) -> [u8; N] {
    const { assert!(N <= 32) };
    let bits = u32::try_from(N * 8).expect("at most 256");
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC accepts keys of any length");
    mac.update(&1u32.to_be_bytes());
    mac.update(label);
    mac.update(&[0]);
    mac.update(context);
    mac.update(&bits.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let mut out = [0u8; N];
    out.copy_from_slice(&digest[..N]);
    out
}
