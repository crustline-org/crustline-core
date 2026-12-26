//! The device check: a computer proves once that it has a hardware TPM 2.0
//! chip, and from then on its chip signs every sign-in.
//!
//! See `docs/device-check.md`. The verification itself is in the crate
//! `crustline-device`; here is what the node remembers between the two
//! requests of an enrollment.

use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result, ensure};
use crustline_device::{
    Challenge, KeyRole, ManufacturerRoots, PublicArea, device_id, make_credential,
    verify_certification, verify_endorsement_certificate,
};
use crustline_net::random;
use getrandom::SysRng;

use crate::newest::Newest;

/// How long a computer has to answer, in milliseconds. Creating keys in a
/// chip can take half a minute.
const ENROLLMENT_LIFETIME: u64 = 120_000;
/// Most enrollments that are open at the same time, see
/// [`Newest`].
const MAX_ENROLLMENTS: usize = 10_000;

pub struct DeviceCheck {
    roots: ManufacturerRoots,
    salt: [u8; 32],
    pending: Mutex<Newest<[u8; 32], Pending>>,
}

struct Pending {
    secret: [u8; 32],
    nonce: [u8; 32],
    attestation_key: PublicArea,
    device: [u8; 32],
    expires: u64,
}

/// What a computer gets at the beginning of an enrollment.
pub struct Enrollment {
    pub id: [u8; 32],
    /// Only the chip can take the secret out of this.
    pub challenge: Challenge,
    /// What the certification of the login key has to answer.
    pub nonce: [u8; 32],
    /// In Unix milliseconds.
    pub expires: u64,
}

/// A login key that is proven to live in a chip of a trusted manufacturer.
pub struct Enrolled {
    /// The name of the login key, by which sign-ins refer to it.
    pub name: Vec<u8>,
    pub device: [u8; 32],
    pub login_key: Vec<u8>,
}

/// What the answer of a computer has to contain.
pub struct Answer<'a> {
    pub id: [u8; 32],
    pub secret: &'a [u8],
    pub login_key: &'a [u8],
    pub statement: &'a [u8],
    pub signature: &'a [u8],
}

impl DeviceCheck {
    /// `salt` is the secret with which this server names computers.
    pub fn new(roots: ManufacturerRoots, salt: [u8; 32]) -> Self {
        Self {
            roots,
            salt,
            pending: Mutex::new(Newest::new(MAX_ENROLLMENTS)),
        }
    }

    /// Checks the certificate of the chip and asks it to prove that the
    /// attestation key is its own. The reason of a refusal is for people.
    pub fn begin(
        &self,
        certificate: &[u8],
        intermediates: &[&[u8]],
        attestation_key: &[u8],
        now: u64,
    ) -> Result<Enrollment, &'static str> {
        let endorsement_key =
            verify_endorsement_certificate(&self.roots, certificate, intermediates, now / 1000)
                .map_err(|_| "the chip is not certified by a manufacturer this server trusts")?;
        let attestation_key = PublicArea::parse(attestation_key, KeyRole::Attestation)
            .map_err(|_| "the attestation key is not acceptable")?;
        let no_random = |_| "the server has no random numbers";
        let [id, secret, nonce] =
            [random(), random(), random()].map(|bytes| bytes.map_err(no_random));
        let (id, secret, nonce) = (id?, secret?, nonce?);
        let challenge = make_credential(&mut SysRng, &endorsement_key, &attestation_key, &secret)
            .map_err(|_| "the chip cannot be asked")?;
        let expires = now + ENROLLMENT_LIFETIME;
        let pending = Pending {
            secret,
            nonce,
            attestation_key,
            device: device_id(&self.salt, &endorsement_key),
            expires,
        };
        self.pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(id, pending);
        Ok(Enrollment {
            id,
            challenge,
            nonce,
            expires,
        })
    }

    /// Checks that the chip returned the secret and certified the login key.
    pub fn finish(&self, answer: &Answer<'_>, now: u64) -> Result<Enrolled, &'static str> {
        // Removed before anything else, so that an enrollment gets one try.
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&answer.id);
        let pending = pending
            .filter(|pending| pending.expires > now)
            .ok_or("this enrollment is unknown, used or too old")?;
        if answer.secret != pending.secret {
            return Err("the chip did not return the secret");
        }
        let login_key = PublicArea::parse(answer.login_key, KeyRole::Login)
            .map_err(|_| "the login key is not acceptable")?;
        verify_certification(
            &pending.attestation_key,
            &login_key,
            &pending.nonce,
            answer.statement,
            answer.signature,
        )
        .map_err(|_| "the chip did not certify the login key")?;
        Ok(Enrolled {
            name: login_key.name(),
            device: pending.device,
            login_key: answer.login_key.to_vec(),
        })
    }
}

/// Reads the certificates of the chip manufacturers that the owner trusts.
///
/// Every certificate file in `directory` is trusted: whatever it has issued
/// passes. The files in its subdirectory `between`, if there is one, are
/// certificates that manufacturers issued below those, for computers that
/// do not send them. They are not trusted by themselves.
///
/// A certificate file ends with `.der`, `.cer` or `.crt` and is in DER form.
pub fn read_roots(directory: &Path) -> Result<ManufacturerRoots> {
    let roots = certificates_in(directory)?;
    ensure!(
        !roots.is_empty(),
        "{} has no certificates (*.der, *.cer, *.crt), so no computer could pass the device check",
        directory.display()
    );
    let between = directory.join("between");
    let between = if between.is_dir() {
        certificates_in(&between)?
    } else {
        Vec::new()
    };
    let roots = ManufacturerRoots::from_der(roots.iter().map(Vec::as_slice))
        .map_err(|error| anyhow::anyhow!("{}: {error}", directory.display()))?;
    Ok(roots.with_certificates_between(between.iter().map(Vec::as_slice)))
}

fn certificates_in(directory: &Path) -> Result<Vec<Vec<u8>>> {
    let entries = std::fs::read_dir(directory)
        .with_context(|| format!("cannot read {}", directory.display()))?;
    let mut certificates = Vec::new();
    for entry in entries {
        let path = entry?.path();
        let is_certificate = path.extension().is_some_and(|extension| {
            ["der", "cer", "crt"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        });
        if is_certificate && path.is_file() {
            let certificate =
                std::fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
            ensure!(
                !certificate.starts_with(b"-----"),
                "{} is in text form; the node reads certificates in DER form",
                path.display()
            );
            certificates.push(certificate);
        }
    }
    Ok(certificates)
}
