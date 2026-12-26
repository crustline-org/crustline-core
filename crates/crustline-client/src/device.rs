//! What the chip of the player's computer does for a server that checks
//! devices.
//!
//! A server may let in only computers with a hardware TPM 2.0 chip, so that a
//! ban follows the computer and not only the key of the player. The computer
//! enrolls once on such a server, and from then on its chip signs every
//! sign-in. See `docs/device-check.md`.
//!
//! [`Chip`] is what the sign-in needs from the chip, and [`this_computer`]
//! is the chip of this computer. Only Windows is supported so far.

use anyhow::Result;
use sha2::{Digest, Sha256};

/// The chip of this computer, with one attestation key and one login key.
///
/// The methods may take long: a chip needs seconds to make a key and a
/// fraction of a second to sign.
pub trait Chip: Sync {
    /// The certificate of the endorsement key, then the certificates between
    /// it and the root of the manufacturer, all in DER form.
    fn certificates(&self) -> Result<Vec<Vec<u8>>>;

    /// The public area (`TPMT_PUBLIC`) of the attestation key.
    fn attestation_key(&self) -> Result<Vec<u8>>;

    /// Unwraps the secret that a server wrapped for this chip and its
    /// attestation key (`TPM2_ActivateCredential`).
    fn activate(&self, id_object: &[u8], encrypted_secret: &[u8]) -> Result<Vec<u8>>;

    /// The public area of the login key.
    fn login_key(&self) -> Result<Vec<u8>>;

    /// The statement of the attestation key that the login key belongs to
    /// this chip, in answer to `nonce`, and the signature of the statement
    /// (`TPM2_Certify`).
    fn certify_login_key(&self, nonce: &[u8]) -> Result<(Vec<u8>, Vec<u8>)>;

    /// Signs with the login key: RSASSA-PKCS1-v1_5 with SHA-256.
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>>;
}

impl Chip for crustline_chip::Chip {
    fn certificates(&self) -> Result<Vec<Vec<u8>>> {
        self.certificates()
    }

    fn attestation_key(&self) -> Result<Vec<u8>> {
        self.attestation_key()
    }

    fn activate(&self, id_object: &[u8], encrypted_secret: &[u8]) -> Result<Vec<u8>> {
        self.activate(id_object, encrypted_secret)
    }

    fn login_key(&self) -> Result<Vec<u8>> {
        self.login_key()
    }

    fn certify_login_key(&self, nonce: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
        self.certify_login_key(nonce)
    }

    fn sign(&self, message: &[u8]) -> Result<Vec<u8>> {
        self.sign(message)
    }
}

/// The chip of this computer, if it has one that this program can use.
///
/// The person's keys in the chip are kept beside their other settings. They
/// are of no use on another computer.
#[cfg(windows)]
pub fn this_computer() -> Option<crustline_chip::Chip> {
    let settings = std::env::var_os("LOCALAPPDATA")?;
    let keys = std::path::Path::new(&settings)
        .join("Crustline")
        .join("device");
    crustline_chip::Chip::of_this_computer(keys).ok()
}

/// The chip of this computer, if it has one that this program can use.
#[cfg(not(windows))]
pub fn this_computer() -> Option<crustline_chip::Chip> {
    None
}

/// The name by which a chip and a server refer to a key: the algorithm of
/// the hash, then the SHA-256 hash of the public area.
pub fn key_name(public_area: &[u8]) -> Vec<u8> {
    let mut name = vec![0x00, 0x0B];
    name.extend_from_slice(&Sha256::digest(public_area));
    name
}

/// The server lets in only computers that pass the device check, and this
/// one cannot: it has no chip that this program can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceRequired;

impl std::fmt::Display for DeviceRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "this server lets in only computers with a hardware TPM 2.0 chip, \
             and this computer has none that this program can use",
        )
    }
}

impl std::error::Error for DeviceRequired {}
