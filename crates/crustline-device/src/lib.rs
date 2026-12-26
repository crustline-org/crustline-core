//! Device check: proof that a player's signing key lives in a hardware
//! TPM 2.0 chip.
//!
//! This crate is the verifier's half. It never talks to a chip, so the node
//! can run it on any machine. The player's half runs in the client.
//!
//! The check has three parts.
//!
//! 1. **Activation, once per device and server.** The client sends the public
//!    area of an attestation key it created in the chip. The node wraps a
//!    random secret with [`make_credential`] so that only the chip holding
//!    both the endorsement key and that attestation key can unwrap it. A
//!    client that returns the secret has proved where the attestation key
//!    lives.
//! 2. **Certification, once per device and server.** The attestation key
//!    certifies an ordinary signing key of the same chip. The node checks the
//!    statement with [`verify_certification`].
//! 3. **Login, every session.** The certified key signs the login transcript.
//!    The node checks it with [`verify_login_signature`].
//!
//! Before any of that is trusted, [`verify_endorsement_certificate`] checks
//! that the endorsement key belongs to a chip made by a manufacturer the node
//! trusts. Without it a software chip passes every other step.

mod attest;
mod credential;
mod endorsement;
mod public;
#[cfg(feature = "software-chip")]
pub mod software;
mod wire;

pub use attest::{verify_certification, verify_login_signature};
pub use credential::{Challenge, EndorsementKey, device_id, make_credential};
pub use endorsement::{
    ManufacturerRoots, unverified_endorsement_key, verify_endorsement_certificate,
};
pub use public::{KeyRole, PublicArea};

/// Why a device check was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// A structure sent by the client ends early or has a length that does
    /// not fit.
    Malformed,
    /// The key uses an algorithm this version does not accept.
    UnsupportedAlgorithm,
    /// The key could leave the chip, or may be used in a way its role forbids.
    WeakKey,
    /// The endorsement key is not a usable RSA key.
    BadEndorsementKey,
    /// A certificate given as a manufacturer root cannot be used as one.
    BadRoot,
    /// The endorsement certificate does not lead to a trusted manufacturer,
    /// is outside its validity period, or is not an endorsement certificate.
    UntrustedChip,
    /// The secret to wrap is empty or too long for the key's hash.
    BadSecret,
    /// The statement was not produced inside a TPM, or is not a certification.
    NotACertification,
    /// The statement answers a different challenge.
    WrongNonce,
    /// The statement certifies a different key.
    WrongKey,
    /// The signature does not verify.
    BadSignature,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Malformed => "the structure is malformed",
            Self::UnsupportedAlgorithm => "the key uses an unsupported algorithm",
            Self::WeakKey => "the key is not bound to the chip as its role requires",
            Self::BadEndorsementKey => "the endorsement key is not a usable RSA key",
            Self::BadRoot => "a manufacturer root certificate is not usable",
            Self::UntrustedChip => "the chip is not certified by a trusted manufacturer",
            Self::BadSecret => "the secret is empty or too long",
            Self::NotACertification => "the statement is not a TPM key certification",
            Self::WrongNonce => "the statement answers a different challenge",
            Self::WrongKey => "the statement certifies a different key",
            Self::BadSignature => "the signature does not verify",
        })
    }
}

impl std::error::Error for Error {}
