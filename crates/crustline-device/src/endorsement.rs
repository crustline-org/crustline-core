//! The endorsement certificate: the manufacturer's statement that a key
//! lives in one of its chips.

use rustls_pki_types::{CertificateDer, TrustAnchor, UnixTime};
use webpki::{EndEntityCert, KeyUsage, anchor_from_trusted_cert};

use crate::Error;
use crate::credential::EndorsementKey;

/// `tcg-kp-EKCertificate`, 2.23.133.8.1: the certificate was issued for an
/// endorsement key and for nothing else.
const EK_CERTIFICATE_USAGE: &[u8] = &[0x67, 0x81, 0x05, 0x08, 0x01];

/// `rsaEncryption` and `id-RSAES-OAEP`. Some manufacturers label the
/// endorsement key with the second; the key inside is the same.
const RSA_KEY_ALGORITHMS: [&[u8]; 2] = [
    &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01],
    &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x07],
];

/// The chip manufacturers a node trusts, as their root certificates.
///
/// Which roots to trust is the node's choice. A root in this list vouches for
/// every chip certified under it, so a root of a software TPM must never be
/// added.
#[derive(Debug, Clone)]
pub struct ManufacturerRoots {
    anchors: Vec<TrustAnchor<'static>>,
}

impl ManufacturerRoots {
    /// Reads root certificates in DER form.
    ///
    /// # Errors
    ///
    /// Fails when one of them is not a certificate that can anchor a chain.
    pub fn from_der<'a>(roots: impl IntoIterator<Item = &'a [u8]>) -> Result<Self, Error> {
        let anchors = roots
            .into_iter()
            .map(|der| {
                anchor_from_trusted_cert(&CertificateDer::from(der))
                    .map(|anchor| anchor.to_owned())
                    .map_err(|_| Error::BadRoot)
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { anchors })
    }
}

/// Checks an endorsement certificate and returns the endorsement key in it.
///
/// `certificate` and `intermediates` come from the client, in DER form.
/// `now` is the current time in seconds since the Unix epoch.
///
/// The certificate must chain to one of `roots`, every certificate of the
/// chain must be within its validity period, every issuer must be allowed to
/// issue certificates, and the certificate must be marked as an endorsement
/// certificate. Revocation is not checked.
///
/// # Errors
///
/// [`Error::UntrustedChip`] when the chain does not hold, and
/// [`Error::BadEndorsementKey`] when the certified key is not RSA 2048.
pub fn verify_endorsement_certificate(
    roots: &ManufacturerRoots,
    certificate: &[u8],
    intermediates: &[&[u8]],
    now: u64,
) -> Result<EndorsementKey, Error> {
    let certificate = CertificateDer::from(certificate);
    let intermediates: Vec<CertificateDer<'_>> = intermediates
        .iter()
        .map(|der| CertificateDer::from(*der))
        .collect();
    let end_entity = EndEntityCert::try_from(&certificate).map_err(|_| Error::UntrustedChip)?;
    end_entity
        .verify_for_usage(
            webpki::ALL_VERIFICATION_ALGS,
            &roots.anchors,
            &intermediates,
            UnixTime::since_unix_epoch(std::time::Duration::from_secs(now)),
            // The certificates of a manufacturer's own authorities usually
            // name no usage at all, and this rule applies to the whole chain.
            KeyUsage::required_if_present(EK_CERTIFICATE_USAGE),
            None,
            None,
        )
        .map_err(|_| Error::UntrustedChip)?;
    // The endorsement certificate itself has to name the usage.
    if !names_ek_usage(&certificate).unwrap_or(false) {
        return Err(Error::UntrustedChip);
    }

    let spki = end_entity.subject_public_key_info();
    let (modulus, exponent) = rsa_public_key(spki.as_ref()).ok_or(Error::BadEndorsementKey)?;
    EndorsementKey::from_rsa(modulus, exponent)
}

/// The key that a certificate names, without any check of who made the
/// certificate.
///
/// For tools that try a chip. A server has to use
/// [`verify_endorsement_certificate`]: anybody can write a certificate.
///
/// # Errors
///
/// [`Error::UntrustedChip`] when it is not a certificate, and
/// [`Error::BadEndorsementKey`] when the key in it is not RSA 2048.
pub fn unverified_endorsement_key(certificate: &[u8]) -> Result<EndorsementKey, Error> {
    let certificate = CertificateDer::from(certificate);
    let end_entity = EndEntityCert::try_from(&certificate).map_err(|_| Error::UntrustedChip)?;
    let spki = end_entity.subject_public_key_info();
    let (modulus, exponent) = rsa_public_key(spki.as_ref()).ok_or(Error::BadEndorsementKey)?;
    EndorsementKey::from_rsa(modulus, exponent)
}

/// `id-ce-extKeyUsage`, 2.5.29.37.
const EXTENDED_KEY_USAGE: &[u8] = &[0x55, 0x1D, 0x25];

/// Whether a certificate lists the endorsement usage among its extended key
/// usages. `None` when the certificate cannot be walked.
fn names_ek_usage(certificate: &[u8]) -> Option<bool> {
    let (certificate, _) = der(certificate, 0x30)?;
    let (mut fields, _) = der(certificate, 0x30)?;
    // Everything before the extensions, which sit in the field tagged [3].
    let extensions = loop {
        let (tag, content, rest) = tlv(fields)?;
        if tag == 0xA3 {
            break content;
        }
        if rest.is_empty() {
            return Some(false);
        }
        fields = rest;
    };
    let (mut extensions, _) = der(extensions, 0x30)?;
    while !extensions.is_empty() {
        let (extension, rest) = der(extensions, 0x30)?;
        extensions = rest;
        let (oid, after_oid) = der(extension, 0x06)?;
        if oid != EXTENDED_KEY_USAGE {
            continue;
        }
        // An optional "critical" flag, then the value.
        let after_flag = match tlv(after_oid)? {
            (0x01, _, rest) => rest,
            _ => after_oid,
        };
        let (value, _) = der(after_flag, 0x04)?;
        let (mut usages, _) = der(value, 0x30)?;
        while !usages.is_empty() {
            let (usage, rest) = der(usages, 0x06)?;
            if usage == EK_CERTIFICATE_USAGE {
                return Some(true);
            }
            usages = rest;
        }
        return Some(false);
    }
    Some(false)
}

/// Reads the modulus and the exponent out of a `SubjectPublicKeyInfo`.
fn rsa_public_key(spki: &[u8]) -> Option<(&[u8], u32)> {
    let (spki, rest) = der(spki, 0x30)?;
    if !rest.is_empty() {
        return None;
    }
    let (algorithm, rest) = der(spki, 0x30)?;
    let (oid, _parameters) = der(algorithm, 0x06)?;
    if !RSA_KEY_ALGORITHMS.contains(&oid) {
        return None;
    }
    let (bits, rest) = der(rest, 0x03)?;
    if !rest.is_empty() {
        return None;
    }
    // The first byte of a bit string counts unused bits; a key has none.
    let (&unused, key) = bits.split_first()?;
    if unused != 0 {
        return None;
    }
    let (key, rest) = der(key, 0x30)?;
    if !rest.is_empty() {
        return None;
    }
    let (modulus, rest) = der(key, 0x02)?;
    let (exponent, rest) = der(rest, 0x02)?;
    if !rest.is_empty() {
        return None;
    }
    // A positive integer whose top bit is set carries one leading zero byte.
    let modulus = match modulus.split_first()? {
        (0, tail) => tail,
        _ => modulus,
    };
    if exponent.is_empty() || exponent.len() > 4 || exponent[0] & 0x80 != 0 {
        return None;
    }
    let exponent = exponent
        .iter()
        .fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte));
    Some((modulus, exponent))
}

/// Splits one DER value with the given tag off the front: its content and
/// what follows it.
fn der(input: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    match tlv(input)? {
        (found, content, rest) if found == tag => Some((content, rest)),
        _ => None,
    }
}

/// Splits one DER value off the front: its tag, its content and what follows.
fn tlv(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = input.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (len, rest) = if first < 0x80 {
        (usize::from(first), rest)
    } else {
        let count = usize::from(first & 0x7F);
        if count == 0 || count > 2 || rest.len() < count {
            return None;
        }
        let (len_bytes, rest) = rest.split_at(count);
        (
            len_bytes
                .iter()
                .fold(0usize, |acc, byte| (acc << 8) | usize::from(*byte)),
            rest,
        )
    };
    if rest.len() < len {
        return None;
    }
    let (content, rest) = rest.split_at(len);
    Some((tag, content, rest))
}
