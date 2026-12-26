//! The endorsement certificate check against certificates of a made-up chip
//! manufacturer. `tests/vectors/make-certificates.sh` builds them.

use crustline_device::{EndorsementKey, Error, ManufacturerRoots, verify_endorsement_certificate};

macro_rules! certificate {
    ($name:literal) => {
        include_bytes!(concat!("vectors/certificates/", $name, ".der")).as_slice()
    };
}

const ROOT: &[u8] = certificate!("root");
const INTERMEDIATE: &[u8] = certificate!("intermediate");
const EK: &[u8] = certificate!("ek");

/// 1 January 2027. The certificates are valid from late 2026 for a century.
const NOW: u64 = 1_798_761_600;

fn roots() -> ManufacturerRoots {
    ManufacturerRoots::from_der([ROOT]).unwrap()
}

#[test]
fn a_chip_of_a_trusted_manufacturer_is_accepted() {
    let key = verify_endorsement_certificate(&roots(), EK, &[INTERMEDIATE], NOW).unwrap();
    let modulus = hex::decode(include_str!("vectors/certificates/ek.modulus.hex").trim()).unwrap();
    assert_eq!(key, EndorsementKey::from_rsa(&modulus, 65_537).unwrap());
}

#[test]
fn a_software_chip_that_signs_its_own_certificate_is_refused() {
    assert_eq!(
        verify_endorsement_certificate(&roots(), certificate!("software"), &[], NOW),
        Err(Error::UntrustedChip)
    );
}

#[test]
fn a_chip_of_an_unknown_manufacturer_is_refused() {
    let certificate = certificate!("ek-of-other-maker");
    let other_root = certificate!("other-root");
    // Sending the unknown root along does not make it trusted.
    assert_eq!(
        verify_endorsement_certificate(&roots(), certificate, &[other_root], NOW),
        Err(Error::UntrustedChip)
    );
    // The same certificate passes once the node trusts that manufacturer.
    let both = ManufacturerRoots::from_der([ROOT, other_root]).unwrap();
    assert!(verify_endorsement_certificate(&both, certificate, &[], NOW).is_ok());
}

#[test]
fn a_missing_intermediate_is_refused() {
    assert_eq!(
        verify_endorsement_certificate(&roots(), EK, &[], NOW),
        Err(Error::UntrustedChip)
    );
}

#[test]
fn a_certificate_for_another_purpose_is_refused() {
    assert_eq!(
        verify_endorsement_certificate(
            &roots(),
            certificate!("ek-without-usage"),
            &[INTERMEDIATE],
            NOW
        ),
        Err(Error::UntrustedChip)
    );
}

#[test]
fn an_issuer_that_may_not_issue_is_refused() {
    assert_eq!(
        verify_endorsement_certificate(
            &roots(),
            certificate!("ek-under-leaf"),
            &[certificate!("leaf")],
            NOW
        ),
        Err(Error::UntrustedChip)
    );
}

#[test]
fn certificates_outside_their_validity_are_refused() {
    for now in [0, 5_000_000_000] {
        assert_eq!(
            verify_endorsement_certificate(&roots(), EK, &[INTERMEDIATE], now),
            Err(Error::UntrustedChip),
            "at {now}"
        );
    }
}

#[test]
fn a_changed_certificate_is_refused() {
    let mut changed = EK.to_vec();
    let last = changed.len() - 1;
    changed[last] ^= 1;
    assert_eq!(
        verify_endorsement_certificate(&roots(), &changed, &[INTERMEDIATE], NOW),
        Err(Error::UntrustedChip)
    );
    assert_eq!(
        verify_endorsement_certificate(&roots(), &EK[..EK.len() - 1], &[INTERMEDIATE], NOW),
        Err(Error::UntrustedChip)
    );
}

#[test]
fn a_short_endorsement_key_is_refused() {
    assert_eq!(
        verify_endorsement_certificate(&roots(), certificate!("short"), &[INTERMEDIATE], NOW),
        Err(Error::BadEndorsementKey)
    );
}

#[test]
fn something_that_is_not_a_certificate_is_not_a_root() {
    assert_eq!(
        ManufacturerRoots::from_der([&b"not a certificate"[..]]).err(),
        Some(Error::BadRoot)
    );
}

#[test]
fn a_tool_can_read_the_key_without_trusting_the_certificate() {
    let certificate = include_bytes!("vectors/certificates/software.der");
    crustline_device::unverified_endorsement_key(certificate).unwrap();
    assert!(crustline_device::unverified_endorsement_key(b"not a certificate").is_err());
}

#[test]
fn an_issuer_under_another_name_is_found_by_its_key() {
    // Chips of one manufacturer name their issuer as it was called before
    // an update. The signature is by the same key.
    let certificate = certificate!("ek-of-renamed-issuer");
    let key = verify_endorsement_certificate(&roots(), certificate, &[INTERMEDIATE], NOW).unwrap();
    assert_eq!(
        key,
        verify_endorsement_certificate(&roots(), EK, &[INTERMEDIATE], NOW).unwrap()
    );
    assert_eq!(
        verify_endorsement_certificate(&roots(), certificate, &[], NOW),
        Err(Error::UntrustedChip)
    );
}

#[test]
fn the_identifier_of_a_key_is_no_proof_of_the_key() {
    // The forger's certificate claims the identifier of the manufacturer's
    // key, and so does the certificate it has issued.
    let (certificate, forger) = (certificate!("ek-of-forger"), certificate!("forger"));
    for between in [
        &[forger, INTERMEDIATE][..],
        &[INTERMEDIATE, forger],
        &[forger],
    ] {
        assert_eq!(
            verify_endorsement_certificate(&roots(), certificate, between, NOW),
            Err(Error::UntrustedChip)
        );
    }
}

#[test]
fn certificates_in_any_order_and_with_strangers_among_them_are_followed() {
    let between = [
        certificate!("forger"),
        b"not a certificate".as_slice(),
        certificate!("other-root"),
        INTERMEDIATE,
        EK,
    ];
    assert!(verify_endorsement_certificate(&roots(), EK, &between, NOW).is_ok());
}

#[test]
fn an_issuer_for_something_else_is_refused() {
    let certificate = certificate!("ek-under-issuer-for-servers");
    assert_eq!(
        verify_endorsement_certificate(&roots(), certificate, &[certificate!("for-servers")], NOW),
        Err(Error::UntrustedChip)
    );
}

#[test]
fn an_issuer_with_a_rule_that_the_check_does_not_know_is_refused() {
    let certificate = certificate!("ek-under-issuer-with-rule");
    assert_eq!(
        verify_endorsement_certificate(&roots(), certificate, &[certificate!("with-rule")], NOW),
        Err(Error::UntrustedChip)
    );
}

#[test]
fn the_node_can_know_certificates_that_a_computer_does_not_send() {
    let roots = roots().with_certificates_between([INTERMEDIATE, certificate!("forger")]);
    assert!(verify_endorsement_certificate(&roots, EK, &[], NOW).is_ok());
    // Knowing a certificate is not trusting it.
    let stranger = ManufacturerRoots::from_der([certificate!("other-root")])
        .unwrap()
        .with_certificates_between([INTERMEDIATE, ROOT]);
    assert_eq!(
        verify_endorsement_certificate(&stranger, EK, &[], NOW),
        Err(Error::UntrustedChip)
    );
}
