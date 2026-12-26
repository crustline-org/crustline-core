//! The verifier against statements recorded from a hardware TPM 2.0 chip.
//!
//! `tests/vectors/hardware-chip.json` holds one certification and one
//! signature produced by a real chip. Unlike the software stand-in, the chip
//! was not written by the authors of this crate.

use crustline_device::{Error, KeyRole, PublicArea, verify_certification, verify_login_signature};

struct Vectors {
    attestation_key: Vec<u8>,
    login_key: Vec<u8>,
    nonce: Vec<u8>,
    statement: Vec<u8>,
    statement_signature: Vec<u8>,
    message: Vec<u8>,
    message_signature: Vec<u8>,
}

fn vectors() -> Vectors {
    let json: serde_json::Value =
        serde_json::from_str(include_str!("vectors/hardware-chip.json")).unwrap();
    let field = |name: &str| hex::decode(json[name].as_str().unwrap()).unwrap();
    Vectors {
        attestation_key: field("attestation_key_tpmt_public"),
        login_key: field("signing_key_tpmt_public"),
        nonce: field("nonce"),
        statement: field("tpms_attest"),
        statement_signature: field("tpms_attest_signature"),
        message: field("message"),
        message_signature: field("message_signature"),
    }
}

#[test]
fn a_hardware_chip_passes_certification_and_login() {
    let v = vectors();
    let attestation = PublicArea::parse(&v.attestation_key, KeyRole::Attestation).unwrap();
    let login = PublicArea::parse(&v.login_key, KeyRole::Login).unwrap();
    verify_certification(
        &attestation,
        &login,
        &v.nonce,
        &v.statement,
        &v.statement_signature,
    )
    .unwrap();
    verify_login_signature(&login, &v.message, &v.message_signature).unwrap();
}

#[test]
fn a_hardware_statement_is_bound_to_its_nonce_and_bytes() {
    let v = vectors();
    let attestation = PublicArea::parse(&v.attestation_key, KeyRole::Attestation).unwrap();
    let login = PublicArea::parse(&v.login_key, KeyRole::Login).unwrap();

    let mut other_nonce = v.nonce.clone();
    other_nonce[0] ^= 1;
    assert_eq!(
        verify_certification(
            &attestation,
            &login,
            &other_nonce,
            &v.statement,
            &v.statement_signature
        ),
        Err(Error::WrongNonce)
    );

    let mut changed = v.statement.clone();
    *changed.last_mut().unwrap() ^= 1;
    assert_eq!(
        verify_certification(
            &attestation,
            &login,
            &v.nonce,
            &changed,
            &v.statement_signature
        ),
        Err(Error::BadSignature)
    );

    let mut other_message = v.message.clone();
    other_message[0] ^= 1;
    assert_eq!(
        verify_login_signature(&login, &other_message, &v.message_signature),
        Err(Error::BadSignature)
    );
}

#[test]
fn the_keys_of_a_hardware_chip_keep_their_roles() {
    let v = vectors();
    assert_eq!(
        PublicArea::parse(&v.login_key, KeyRole::Attestation),
        Err(Error::WeakKey)
    );
    assert_eq!(
        PublicArea::parse(&v.attestation_key, KeyRole::Login),
        Err(Error::WeakKey)
    );
}
