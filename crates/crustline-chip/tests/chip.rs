//! The chip of a computer against the check of a server, with a stand-in
//! that answers the commands as a chip behind Windows does.

mod stand_in;

use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use crustline_chip::Chip;
use crustline_chip::activation::{self, Activator};
use crustline_chip::tpm::{Key, Tpm};
use crustline_device::{
    KeyRole, PublicArea, make_credential, verify_certification, verify_login_signature,
};
use getrandom::SysRng;
use stand_in::{Access, StandIn};

/// The service, without the pipe between it and the program.
struct Service(Arc<StandIn>);

impl Activator for Service {
    fn activate(&self, key: &Key, id_object: &[u8], encrypted_secret: &[u8]) -> Result<Vec<u8>> {
        let request = activation::request(key, id_object, encrypted_secret)?;
        assert_eq!(activation::len(&request, 4), Some(request.len()));
        let mut tpm = Tpm::new(self.0.connect(Access::System));
        let answer = activation::answer(&mut tpm, &request);
        assert_eq!(activation::len(&answer, 1), Some(answer.len()));
        activation::secret(&answer)
    }
}

/// The chip as a program of a person sees it.
fn chip(stand_in: &Arc<StandIn>, keys: &Path) -> Chip {
    Chip::new(
        Box::new(stand_in.connect(Access::Person)),
        Box::new(Service(stand_in.clone())),
        Box::new(|| Ok(vec![b"certificate".to_vec()])),
        keys.to_owned(),
    )
}

/// What a server does with a computer that enrolls and then signs in.
fn check(stand_in: &StandIn, chip: &Chip) -> Result<()> {
    let attestation = PublicArea::parse(&chip.attestation_key()?, KeyRole::Attestation)?;
    let secret = [7; 32];
    let endorsement = stand_in.endorsement_key();
    let challenge = make_credential(&mut SysRng, &endorsement, &attestation, &secret)?;
    let unwrapped = chip.activate(&challenge.id_object, &challenge.encrypted_secret)?;
    assert_eq!(unwrapped, secret);

    let login = PublicArea::parse(&chip.login_key()?, KeyRole::Login)?;
    let nonce = [9; 32];
    let (statement, signature) = chip.certify_login_key(&nonce)?;
    verify_certification(&attestation, &login, &nonce, &statement, &signature)?;

    let message = b"a sign-in";
    verify_login_signature(&login, message, &chip.sign(message)?)?;
    Ok(())
}

#[test]
fn a_computer_passes_the_check_of_a_server() {
    let stand_in = Arc::new(StandIn::new());
    let keys = tempfile::tempdir().unwrap();
    let chip = chip(&stand_in, keys.path());
    check(&stand_in, &chip).unwrap();
    assert_eq!(chip.certificates().unwrap(), [b"certificate"]);
    assert_eq!(stand_in.left_in_the_chip(), 0);
}

#[test]
fn the_keys_are_made_once() {
    let stand_in = Arc::new(StandIn::new());
    let keys = tempfile::tempdir().unwrap();
    let first = chip(&stand_in, keys.path());
    let (attestation, login) = (first.attestation_key().unwrap(), first.login_key().unwrap());
    assert_ne!(attestation, login);

    let again = chip(&stand_in, keys.path());
    assert_eq!(again.attestation_key().unwrap(), attestation);
    assert_eq!(again.login_key().unwrap(), login);
    assert_eq!(stand_in.keys_made(), 2);
    check(&stand_in, &again).unwrap();
}

#[test]
fn keys_of_another_chip_are_replaced() {
    let keys = tempfile::tempdir().unwrap();
    let other = Arc::new(StandIn::new());
    let old = chip(&other, keys.path()).login_key().unwrap();

    let stand_in = Arc::new(StandIn::new());
    let chip = chip(&stand_in, keys.path());
    assert_ne!(chip.login_key().unwrap(), old);
    check(&stand_in, &chip).unwrap();

    std::fs::write(keys.path().join("login.key"), b"not a key").unwrap();
    check(&stand_in, &chip).unwrap();
}

#[test]
fn a_program_of_a_person_cannot_unwrap_the_secret_itself() {
    let stand_in = Arc::new(StandIn::new());
    let mut tpm = Tpm::new(stand_in.connect(Access::Person));
    let key = tpm.create(crustline_chip::tpm::ATTESTATION_KEY).unwrap();
    let attestation = PublicArea::parse(&key.public, KeyRole::Attestation).unwrap();
    let endorsement = stand_in.endorsement_key();
    let challenge = make_credential(&mut SysRng, &endorsement, &attestation, &[7; 32]).unwrap();
    let refused = tpm.activate(&key, &challenge.id_object, &challenge.encrypted_secret);
    assert_eq!(
        refused.unwrap_err().to_string(),
        "the chip refused ActivateCredential with code 0x80280400"
    );
    assert_eq!(stand_in.left_in_the_chip(), 0);
}

#[test]
fn the_service_says_what_went_wrong() {
    let stand_in = Arc::new(StandIn::new());
    let keys = tempfile::tempdir().unwrap();
    let chip = chip(&stand_in, keys.path());
    let attestation =
        PublicArea::parse(&chip.attestation_key().unwrap(), KeyRole::Attestation).unwrap();

    // A challenge for another chip.
    let endorsement = StandIn::new().endorsement_key();
    let challenge = make_credential(&mut SysRng, &endorsement, &attestation, &[7; 32]).unwrap();
    let error = chip
        .activate(&challenge.id_object, &challenge.encrypted_secret)
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "the chip refused ActivateCredential with code 0x0000009f"
    );
    assert_eq!(stand_in.left_in_the_chip(), 0);

    let mut tpm = Tpm::new(stand_in.connect(Access::System));
    for request in [&[][..], &[2], &[1, 0, 0, 0, 0, 0, 0, 0], &[1, 0, 1]] {
        let answer = activation::answer(&mut tpm, request);
        assert!(activation::secret(&answer).is_err(), "{request:?}");
    }
    assert!(activation::secret(&[]).is_err());
    assert!(activation::secret(&[0, 0, 1]).is_err());
    assert_eq!(activation::len(&[0, 0], 1), None);
}
