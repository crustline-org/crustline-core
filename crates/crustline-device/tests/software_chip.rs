//! The device check against a software stand-in for the chip.
//!
//! `Chip` below does what a TPM 2.0 does for these three commands, written
//! from the specification and independently of the crate: it unwraps a
//! credential (`TPM2_ActivateCredential`), certifies a key (`TPM2_Certify`)
//! and signs. Its keys are ordinary software keys, so this proves that the
//! verifier and a chip following the specification agree, not that any real
//! chip does.

use aes::Aes128;
use cfb_mode::cipher::KeyIvInit;
use crustline_device::{
    Challenge, EndorsementKey, Error, KeyRole, PublicArea, make_credential, verify_certification,
    verify_login_signature,
};
use getrandom::SysRng;
use hmac::{Hmac, KeyInit, Mac};
use rsa::traits::PublicKeyParts;
use rsa::{Oaep, Pkcs1v15Sign, PrivateKey};
use sha2::{Digest, Sha256};

const ATTESTATION_ATTRIBUTES: u32 = 0x0005_0072;
const LOGIN_ATTRIBUTES: u32 = 0x0004_0072;

fn new_key() -> PrivateKey {
    PrivateKey::new(&mut SysRng, 2048).expect("key generation")
}

/// `TPMT_PUBLIC` of an RSA signing key.
fn public_area(key: &PrivateKey, attributes: u32, scheme: Option<u16>) -> Vec<u8> {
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

fn name_of(public: &[u8]) -> Vec<u8> {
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

fn sign(key: &PrivateKey, message: &[u8]) -> Vec<u8> {
    key.sign(Pkcs1v15Sign::new::<Sha256>(), &Sha256::digest(message))
        .unwrap()
}

struct Chip {
    endorsement: PrivateKey,
    attestation: PrivateKey,
    login: PrivateKey,
}

impl Chip {
    fn new() -> Self {
        Self {
            endorsement: new_key(),
            attestation: new_key(),
            login: new_key(),
        }
    }

    fn endorsement_key(&self) -> EndorsementKey {
        EndorsementKey::from_rsa(&self.endorsement.n().to_be_bytes(), 65_537).unwrap()
    }

    fn attestation_public(&self) -> Vec<u8> {
        public_area(&self.attestation, ATTESTATION_ATTRIBUTES, Some(0x000B))
    }

    fn login_public(&self) -> Vec<u8> {
        public_area(&self.login, LOGIN_ATTRIBUTES, None)
    }

    /// `TPM2_ActivateCredential` for the key named `name`. `None` is the
    /// chip's refusal.
    fn activate(&self, name: &[u8], challenge: &Challenge) -> Option<Vec<u8>> {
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
    fn certify(&self, certified: &[u8], nonce: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let statement = statement(0xFF54_4347, 0x8017, nonce, &name_of(certified));
        let signature = sign(&self.attestation, &statement);
        (statement, signature)
    }
}

/// `TPMS_ATTEST` with a certification body.
fn statement(magic: u32, kind: u16, nonce: &[u8], certified_name: &[u8]) -> Vec<u8> {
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

#[test]
fn a_chip_passes_the_whole_check() {
    let chip = Chip::new();
    let attestation = PublicArea::parse(&chip.attestation_public(), KeyRole::Attestation).unwrap();
    let login = PublicArea::parse(&chip.login_public(), KeyRole::Login).unwrap();

    let secret = [7u8; 32];
    let challenge =
        make_credential(&mut SysRng, &chip.endorsement_key(), &attestation, &secret).unwrap();
    assert_eq!(
        chip.activate(&attestation.name(), &challenge).as_deref(),
        Some(&secret[..])
    );

    let nonce = [9u8; 32];
    let (statement, signature) = chip.certify(login.as_bytes(), &nonce);
    verify_certification(&attestation, &login, &nonce, &statement, &signature).unwrap();

    let transcript = b"crustline login transcript";
    verify_login_signature(&login, transcript, &sign(&chip.login, transcript)).unwrap();
}

#[test]
fn another_chip_cannot_unwrap_the_secret() {
    let chip = Chip::new();
    let other = Chip::new();
    let attestation = PublicArea::parse(&chip.attestation_public(), KeyRole::Attestation).unwrap();
    let challenge = make_credential(
        &mut SysRng,
        &chip.endorsement_key(),
        &attestation,
        &[1u8; 16],
    )
    .unwrap();
    assert_eq!(other.activate(&attestation.name(), &challenge), None);
}

#[test]
fn the_secret_is_bound_to_one_attestation_key() {
    let chip = Chip::new();
    let attestation = PublicArea::parse(&chip.attestation_public(), KeyRole::Attestation).unwrap();
    let challenge = make_credential(
        &mut SysRng,
        &chip.endorsement_key(),
        &attestation,
        &[1u8; 16],
    )
    .unwrap();
    // The same chip, asked to unwrap for a different key of its own.
    let second = public_area(&new_key(), ATTESTATION_ATTRIBUTES, Some(0x000B));
    assert_eq!(chip.activate(&name_of(&second), &challenge), None);
}

#[test]
fn a_changed_challenge_is_refused_by_the_chip() {
    let chip = Chip::new();
    let attestation = PublicArea::parse(&chip.attestation_public(), KeyRole::Attestation).unwrap();
    let challenge = make_credential(
        &mut SysRng,
        &chip.endorsement_key(),
        &attestation,
        &[1u8; 16],
    )
    .unwrap();
    // One byte of the integrity value, one of the encrypted secret, the last.
    for index in [4, 36, challenge.id_object.len() - 1] {
        let mut changed = challenge.clone();
        changed.id_object[index] ^= 1;
        assert_eq!(
            chip.activate(&attestation.name(), &changed),
            None,
            "byte {index}"
        );
    }
}

#[test]
fn secrets_of_bad_length_are_refused() {
    let chip = Chip::new();
    let attestation = PublicArea::parse(&chip.attestation_public(), KeyRole::Attestation).unwrap();
    for secret in [&[][..], &[0u8; 33][..]] {
        assert_eq!(
            make_credential(&mut SysRng, &chip.endorsement_key(), &attestation, secret),
            Err(Error::BadSecret)
        );
    }
}

#[test]
fn keys_that_could_leave_the_chip_are_refused() {
    let key = new_key();
    // Each of fixedTPM, fixedParent and sensitiveDataOrigin is required.
    for missing in [1u32 << 1, 1 << 4, 1 << 5] {
        let public = public_area(&key, LOGIN_ATTRIBUTES & !missing, None);
        assert_eq!(
            PublicArea::parse(&public, KeyRole::Login),
            Err(Error::WeakKey)
        );
        let public = public_area(&key, ATTESTATION_ATTRIBUTES & !missing, Some(0x000B));
        assert_eq!(
            PublicArea::parse(&public, KeyRole::Attestation),
            Err(Error::WeakKey)
        );
    }
}

#[test]
fn an_unrestricted_key_is_not_an_attestation_key() {
    let chip = Chip::new();
    // A login key signs anything, so it could sign a made-up certification.
    let login_as_attestation = public_area(&chip.login, LOGIN_ATTRIBUTES, Some(0x000B));
    assert_eq!(
        PublicArea::parse(&login_as_attestation, KeyRole::Attestation),
        Err(Error::WeakKey)
    );
    assert_eq!(
        PublicArea::parse(&chip.attestation_public(), KeyRole::Login),
        Err(Error::WeakKey)
    );
    // The role is checked again where it matters, whatever the caller parsed.
    let disguised = PublicArea::parse(&chip.login_public(), KeyRole::Login).unwrap();
    assert_eq!(
        make_credential(&mut SysRng, &chip.endorsement_key(), &disguised, &[1u8; 16]),
        Err(Error::WeakKey)
    );
}

#[test]
fn weak_algorithms_are_refused() {
    let key = new_key();
    // SHA-1 as the signing hash of an attestation key.
    let public = public_area(&key, ATTESTATION_ATTRIBUTES, Some(0x0004));
    assert_eq!(
        PublicArea::parse(&public, KeyRole::Attestation),
        Err(Error::UnsupportedAlgorithm)
    );
    // Not an RSA key.
    let mut public = public_area(&key, LOGIN_ATTRIBUTES, None);
    public[1] = 0x23;
    assert_eq!(
        PublicArea::parse(&public, KeyRole::Login),
        Err(Error::UnsupportedAlgorithm)
    );
}

#[test]
fn truncated_and_padded_public_areas_are_refused() {
    let public = public_area(&new_key(), LOGIN_ATTRIBUTES, None);
    for len in 0..public.len() {
        assert!(
            PublicArea::parse(&public[..len], KeyRole::Login).is_err(),
            "length {len}"
        );
    }
    let mut padded = public;
    padded.push(0);
    assert_eq!(
        PublicArea::parse(&padded, KeyRole::Login),
        Err(Error::Malformed)
    );
}

#[test]
fn a_certification_is_checked_field_by_field() {
    let chip = Chip::new();
    let attestation = PublicArea::parse(&chip.attestation_public(), KeyRole::Attestation).unwrap();
    let login = PublicArea::parse(&chip.login_public(), KeyRole::Login).unwrap();
    let nonce = [9u8; 32];
    let (good, signature) = chip.certify(login.as_bytes(), &nonce);

    // Another nonce: a replay of an old statement.
    assert_eq!(
        verify_certification(&attestation, &login, &[8u8; 32], &good, &signature),
        Err(Error::WrongNonce)
    );

    // Another key certified.
    let other = PublicArea::parse(
        &public_area(&new_key(), LOGIN_ATTRIBUTES, None),
        KeyRole::Login,
    )
    .unwrap();
    assert_eq!(
        verify_certification(&attestation, &other, &nonce, &good, &signature),
        Err(Error::WrongKey)
    );

    // Signed by a key other than the activated attestation key.
    let stranger = Chip::new();
    let (by_stranger, signature_by_stranger) = stranger.certify(login.as_bytes(), &nonce);
    assert_eq!(
        verify_certification(
            &attestation,
            &login,
            &nonce,
            &by_stranger,
            &signature_by_stranger
        ),
        Err(Error::BadSignature)
    );

    // One bit of the statement changed after signing.
    let mut changed = good.clone();
    *changed.last_mut().unwrap() ^= 1;
    assert_eq!(
        verify_certification(&attestation, &login, &nonce, &changed, &signature),
        Err(Error::BadSignature)
    );

    // Correctly signed, but not a statement a chip builds, or not a
    // certification.
    let name = login.name();
    for (magic, kind) in [(0x0000_0000, 0x8017), (0xFF54_4347, 0x8018)] {
        let forged = statement(magic, kind, &nonce, &name);
        let signature = sign(&chip.attestation, &forged);
        assert_eq!(
            verify_certification(&attestation, &login, &nonce, &forged, &signature),
            Err(Error::NotACertification)
        );
    }

    // Trailing bytes after a valid statement.
    let mut padded = good;
    padded.push(0);
    let signature = sign(&chip.attestation, &padded);
    assert_eq!(
        verify_certification(&attestation, &login, &nonce, &padded, &signature),
        Err(Error::Malformed)
    );
}

#[test]
fn a_login_signature_covers_the_transcript_and_the_key() {
    let chip = Chip::new();
    let login = PublicArea::parse(&chip.login_public(), KeyRole::Login).unwrap();
    let signature = sign(&chip.login, b"transcript");
    assert_eq!(
        verify_login_signature(&login, b"another transcript", &signature),
        Err(Error::BadSignature)
    );
    let other = PublicArea::parse(
        &public_area(&new_key(), LOGIN_ATTRIBUTES, None),
        KeyRole::Login,
    )
    .unwrap();
    assert_eq!(
        verify_login_signature(&other, b"transcript", &signature),
        Err(Error::BadSignature)
    );
}

#[test]
fn an_endorsement_key_must_be_rsa_2048() {
    let key = new_key();
    let modulus = key.n().to_be_bytes();
    assert!(EndorsementKey::from_rsa(&modulus, 65_537).is_ok());
    assert_eq!(
        EndorsementKey::from_rsa(&modulus[1..], 65_537),
        Err(Error::BadEndorsementKey)
    );
    assert_eq!(
        EndorsementKey::from_rsa(&[0u8; 256], 65_537),
        Err(Error::BadEndorsementKey)
    );
}
