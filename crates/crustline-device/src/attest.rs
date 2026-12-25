//! Checking what the chip signed: the certification of the login key and the
//! login signature itself.

use rsa::{BoxedUint, Pkcs1v15Sign, PublicKey};
use sha2::{Digest, Sha256};

use crate::Error;
use crate::public::{KeyRole, PublicArea};
use crate::wire::Reader;

/// `TPM_GENERATED_VALUE`. The chip puts it first in every statement it builds
/// and refuses to sign outside data that starts with it using a restricted
/// key.
const TPM_GENERATED: u32 = 0xFF54_4347;
/// `TPM_ST_ATTEST_CERTIFY`.
const ATTEST_CERTIFY: u16 = 0x8017;

/// Checks that `attestation_key` certified `login_key` in answer to `nonce`.
///
/// `statement` is the `TPMS_ATTEST` returned by `TPM2_Certify` and
/// `signature` the raw RSA signature over it. `attestation_key` must be the
/// key whose activation the node already confirmed, never one taken from the
/// same message as the statement.
///
/// # Errors
///
/// Fails when either key does not fit its role, the signature does not
/// verify, the statement was not built by a chip, or it names another nonce
/// or another key.
pub fn verify_certification(
    attestation_key: &PublicArea,
    login_key: &PublicArea,
    nonce: &[u8],
    statement: &[u8],
    signature: &[u8],
) -> Result<(), Error> {
    PublicArea::parse(attestation_key.as_bytes(), KeyRole::Attestation)?;
    PublicArea::parse(login_key.as_bytes(), KeyRole::Login)?;
    verify_rsassa(attestation_key, statement, signature)?;

    let mut r = Reader::new(statement);
    if r.u32()? != TPM_GENERATED || r.u16()? != ATTEST_CERTIFY {
        return Err(Error::NotACertification);
    }
    let _qualified_signer = r.sized()?;
    let extra_data = r.sized()?;
    // Clock, reset count, restart count, safe flag, firmware version.
    r.bytes(8 + 4 + 4)?;
    r.u8()?;
    r.bytes(8)?;
    let certified_name = r.sized()?;
    let _qualified_name = r.sized()?;
    r.finish()?;

    if extra_data != nonce {
        return Err(Error::WrongNonce);
    }
    if certified_name != login_key.name() {
        return Err(Error::WrongKey);
    }
    Ok(())
}

/// Checks the signature of a certified login key over the login transcript.
///
/// # Errors
///
/// Fails when `login_key` is not a login key or the signature does not
/// verify.
pub fn verify_login_signature(
    login_key: &PublicArea,
    transcript: &[u8],
    signature: &[u8],
) -> Result<(), Error> {
    PublicArea::parse(login_key.as_bytes(), KeyRole::Login)?;
    verify_rsassa(login_key, transcript, signature)
}

/// RSASSA-PKCS1-v1_5 with SHA-256.
fn verify_rsassa(key: &PublicArea, message: &[u8], signature: &[u8]) -> Result<(), Error> {
    let bits = u32::try_from(key.modulus().len() * 8).map_err(|_| Error::Malformed)?;
    let n = BoxedUint::from_be_slice(key.modulus(), bits).map_err(|_| Error::Malformed)?;
    let public = PublicKey::new(n, BoxedUint::from(key.exponent()))
        .map_err(|_| Error::UnsupportedAlgorithm)?;
    public
        .verify(
            Pkcs1v15Sign::new::<Sha256>(),
            &Sha256::digest(message),
            signature,
        )
        .map_err(|_| Error::BadSignature)
}
