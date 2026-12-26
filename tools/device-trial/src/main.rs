//! Puts the chip of this computer through the device check, with this
//! program in the place of the server.
//!
//! It does what a game and a server do when a computer enrolls and a player
//! signs in, and says how long each step takes. The service for the device
//! check has to run. The keys that it makes in the chip are thrown away.
//!
//! No list of manufacturers is consulted. The program only notes whether the
//! certificate of the chip follows from another one that Windows has for it.
//! So this shows that the chip and this code understand each other, not that
//! a server would trust the chip.

use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, Result, ensure};
use crustline_chip::Chip;
use crustline_device::{
    KeyRole, ManufacturerRoots, PublicArea, make_credential, unverified_endorsement_key,
    verify_certification, verify_endorsement_certificate, verify_login_signature,
};
use getrandom::SysRng;

fn main() -> ExitCode {
    match trial() {
        Ok(()) => {
            println!("\nThis computer passes the device check.");
            ExitCode::SUCCESS
        }
        Err(error) => {
            println!("\nFAILED: {error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn chip(_: &std::path::Path) -> Result<Chip> {
    anyhow::bail!("only Windows is supported so far")
}

#[cfg(windows)]
fn chip(keys: &std::path::Path) -> Result<Chip> {
    Chip::of_this_computer(keys.to_owned())
}

fn trial() -> Result<()> {
    let keys = tempfile::tempdir()?;
    let chip = step("reach the chip", || chip(keys.path()))?;

    let certificates = step("read its certificates", || chip.certificates())?;
    println!("       {} in all", certificates.len());
    let (of_key, others) = certificates.split_first().context("there is none")?;
    let now = std::time::UNIX_EPOCH.elapsed()?.as_secs();
    // Windows does not say which one is the highest. Any will do.
    let follows = (0..others.len()).any(|highest| {
        let between: Vec<&[u8]> = others.iter().map(Vec::as_slice).collect();
        ManufacturerRoots::from_der([others[highest].as_slice()])
            .and_then(|roots| verify_endorsement_certificate(&roots, of_key, &between, now))
            .is_ok()
    });
    if follows {
        println!("       the first one follows from another one");
    } else {
        // The rest of the trial does not depend on it.
        println!("       NOTE: the first one does not follow from any other one");
    }
    let endorsement = step("read the key in the first one", || {
        Ok(unverified_endorsement_key(of_key)?)
    })?;

    let attestation = step("make the attestation key, or load it", || {
        Ok(PublicArea::parse(
            &chip.attestation_key()?,
            KeyRole::Attestation,
        )?)
    })?;
    let mut secret = [0; 32];
    getrandom::fill(&mut secret)?;
    let challenge = make_credential(&mut SysRng, &endorsement, &attestation, &secret)?;
    let unwrapped = step(
        "unwrap the secret of the server, through the service",
        || chip.activate(&challenge.id_object, &challenge.encrypted_secret),
    )?;
    ensure!(unwrapped == secret, "the chip has unwrapped another secret");

    let login = step("make the login key, or load it", || {
        Ok(PublicArea::parse(&chip.login_key()?, KeyRole::Login)?)
    })?;
    let mut nonce = [0; 32];
    getrandom::fill(&mut nonce)?;
    let (statement, signature) = step("certify the login key", || chip.certify_login_key(&nonce))?;
    verify_certification(&attestation, &login, &nonce, &statement, &signature)
        .context("the server would not accept the certification")?;

    for round in ["sign a sign-in", "sign another one", "load the keys again"] {
        if round.starts_with("load") {
            step(round, || chip.login_key().and(chip.attestation_key()))?;
            continue;
        }
        let signature = step(round, || chip.sign(round.as_bytes()))?;
        verify_login_signature(&login, round.as_bytes(), &signature)
            .context("the server would not accept the signature")?;
    }
    Ok(())
}

fn step<T>(name: &str, action: impl FnOnce() -> Result<T>) -> Result<T> {
    let start = Instant::now();
    let result = action();
    let outcome = if result.is_ok() { "ok" } else { "FAILED" };
    println!("[{outcome}] {name} ({} ms)", start.elapsed().as_millis());
    result.with_context(|| format!("cannot {name}"))
}
