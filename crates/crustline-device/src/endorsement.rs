//! The endorsement certificate: the manufacturer's statement that a key
//! lives in one of its chips.

use rustls_pki_types::CertificateDer;
use webpki::anchor_from_trusted_cert;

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

/// More certificates between a chip and a root than any manufacturer has.
const MAX_BETWEEN: usize = 8;

/// The chip manufacturers a node trusts, as their root certificates.
///
/// Which roots to trust is the node's choice. A root in this list vouches for
/// every chip certified under it, so a root of a software TPM must never be
/// added.
#[derive(Debug, Clone)]
pub struct ManufacturerRoots {
    roots: Vec<Vec<u8>>,
    /// Certificates between the roots and what computers send.
    between: Vec<Vec<u8>>,
}

impl ManufacturerRoots {
    /// Reads root certificates in DER form.
    ///
    /// # Errors
    ///
    /// Fails when one of them is not a certificate that can anchor a chain.
    pub fn from_der<'a>(roots: impl IntoIterator<Item = &'a [u8]>) -> Result<Self, Error> {
        let roots = roots
            .into_iter()
            .map(|der| {
                anchor_from_trusted_cert(&CertificateDer::from(der)).map_err(|_| Error::BadRoot)?;
                Certificate::parse(der).ok_or(Error::BadRoot)?;
                Ok(der.to_vec())
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            roots,
            between: Vec::new(),
        })
    }

    /// Adds certificates that the manufacturers issued below their roots.
    ///
    /// A computer does not always have every certificate between its chip
    /// and a root. These are used as if the computer had sent them: they
    /// are not trusted, and count only if they lead to a root.
    #[must_use]
    pub fn with_certificates_between<'a>(
        mut self,
        between: impl IntoIterator<Item = &'a [u8]>,
    ) -> Self {
        self.between.extend(between.into_iter().map(<[u8]>::to_vec));
        self
    }
}

/// Checks an endorsement certificate and returns the endorsement key in it.
///
/// `certificate` and `intermediates` come from the client, in DER form.
/// `now` is the current time in seconds since the Unix epoch.
///
/// The certificate must lead to one of `roots` through `intermediates`, in
/// any order: each certificate on the way is signed by the next one, is
/// within its validity period, and each signer is allowed to issue
/// certificates. The certificate itself must be marked as an endorsement
/// certificate. An issuer that says what its certificates are for must name
/// that usage too. A certificate with a critical extension that the check
/// does not know is refused, which includes name constraints. Revocation is
/// not checked.
///
/// A signer is found by its name or by the identifier of its key. Chips of
/// at least one manufacturer name their issuer differently than the issuer's
/// own certificate does, so the name alone is not enough. What counts is the
/// signature.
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
    let certificate = Certificate::parse(certificate).ok_or(Error::UntrustedChip)?;
    // A certificate that cannot be read cannot be on the way either.
    let sent = intermediates.iter().take(MAX_BETWEEN).copied();
    let known = roots.between.iter().map(Vec::as_slice);
    let between: Vec<Certificate<'_>> = sent.chain(known).filter_map(Certificate::parse).collect();
    let roots: Vec<Certificate<'_>> = roots
        .roots
        .iter()
        .filter_map(|der| Certificate::parse(der))
        .collect();
    let chain = Chain {
        roots: &roots,
        between: &between,
        now,
    };
    if !certificate.names_ek_usage
        || !certificate.is_valid_at(now)
        || !chain.reaches_a_root(&certificate, &mut Vec::new())
    {
        return Err(Error::UntrustedChip);
    }
    let (modulus, exponent) = rsa_public_key(certificate.spki).ok_or(Error::BadEndorsementKey)?;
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
    let certificate = Certificate::parse(certificate).ok_or(Error::UntrustedChip)?;
    let (modulus, exponent) = rsa_public_key(certificate.spki).ok_or(Error::BadEndorsementKey)?;
    EndorsementKey::from_rsa(modulus, exponent)
}

struct Chain<'a> {
    roots: &'a [Certificate<'a>],
    between: &'a [Certificate<'a>],
    now: u64,
}

impl Chain<'_> {
    /// Whether a root has signed `certificate`, or a certificate in between
    /// that reaches a root itself. `below` are the ones in between that are
    /// already on the way.
    fn reaches_a_root(&self, certificate: &Certificate<'_>, below: &mut Vec<usize>) -> bool {
        // A root is trusted as it is: nobody has given it a period.
        let by_a_root = |root: &Certificate<'_>| root.has_signed(certificate, below.len(), true);
        if self.roots.iter().any(by_a_root) {
            return true;
        }
        for (index, signer) in self.between.iter().enumerate() {
            if below.contains(&index)
                || !signer.is_valid_at(self.now)
                || !signer.has_signed(certificate, below.len(), false)
            {
                continue;
            }
            below.push(index);
            if self.reaches_a_root(signer, below) {
                return true;
            }
            below.pop();
        }
        false
    }
}

const BASIC_CONSTRAINTS: &[u8] = &[0x55, 0x1D, 0x13];
const KEY_USAGE: &[u8] = &[0x55, 0x1D, 0x0F];
const SUBJECT_KEY_IDENTIFIER: &[u8] = &[0x55, 0x1D, 0x0E];
const AUTHORITY_KEY_IDENTIFIER: &[u8] = &[0x55, 0x1D, 0x23];
/// The extensions that the check reads.
const UNDERSTOOD: [&[u8]; 5] = [
    BASIC_CONSTRAINTS,
    KEY_USAGE,
    SUBJECT_KEY_IDENTIFIER,
    AUTHORITY_KEY_IDENTIFIER,
    EXTENDED_KEY_USAGE,
];
/// Extensions that limit nothing the check relies on: the alternative name,
/// where a chip says what it is, and the policies.
const ONLY_DESCRIBES: [&[u8]; 2] = [&[0x55, 0x1D, 0x11], &[0x55, 0x1D, 0x20]];
/// `id-ce-extKeyUsage`, 2.5.29.37.
const EXTENDED_KEY_USAGE: &[u8] = &[0x55, 0x1D, 0x25];

/// What the check reads in a certificate.
struct Certificate<'a> {
    /// What the issuer has signed.
    signed: &'a [u8],
    signature_algorithm: &'a [u8],
    signature: &'a [u8],
    issuer: &'a [u8],
    subject: &'a [u8],
    not_before: u64,
    not_after: u64,
    /// The whole `SubjectPublicKeyInfo`.
    spki: &'a [u8],
    key_algorithm: &'a [u8],
    key: &'a [u8],
    key_identifier: Option<&'a [u8]>,
    issuer_key_identifier: Option<&'a [u8]>,
    /// May issue certificates.
    is_issuer: bool,
    /// How many issuers may follow below it, if it says so.
    max_below: Option<usize>,
    /// Says what it and the certificates below it are for.
    limits_usage: bool,
    names_ek_usage: bool,
}

impl<'a> Certificate<'a> {
    fn parse(der_bytes: &'a [u8]) -> Option<Self> {
        let (certificate, rest) = der(der_bytes, 0x30)?;
        if !rest.is_empty() {
            return None;
        }
        let (signed, after) = whole(certificate)?;
        let (fields, _) = der(signed, 0x30)?;
        let (signature_algorithm, after) = der(after, 0x30)?;
        let (signature, after) = bits(after)?;
        if !after.is_empty() {
            return None;
        }

        // The version, if it is there, then the serial number and the
        // algorithm again.
        let fields = match tlv(fields)? {
            (0xA0, _, rest) => rest,
            _ => fields,
        };
        let (_serial, fields) = der(fields, 0x02)?;
        let (_algorithm, fields) = der(fields, 0x30)?;
        let (issuer, fields) = der(fields, 0x30)?;
        let (validity, fields) = der(fields, 0x30)?;
        let (not_before, validity) = time(validity)?;
        let (not_after, _) = time(validity)?;
        let (subject, fields) = der(fields, 0x30)?;
        let (spki, mut fields) = whole(fields)?;
        let (key_info, _) = der(spki, 0x30)?;
        let (key_algorithm, key_bits) = der(key_info, 0x30)?;
        let (key, _) = bits(key_bits)?;

        let mut certificate = Self {
            signed,
            signature_algorithm,
            signature,
            issuer,
            subject,
            not_before,
            not_after,
            spki,
            key_algorithm,
            key,
            key_identifier: None,
            issuer_key_identifier: None,
            is_issuer: false,
            max_below: None,
            limits_usage: false,
            names_ek_usage: false,
        };
        // The extensions sit in the field tagged [3].
        let mut may_sign = true;
        while !fields.is_empty() {
            let (tag, content, rest) = tlv(fields)?;
            fields = rest;
            if tag != 0xA3 {
                continue;
            }
            let (mut extensions, _) = der(content, 0x30)?;
            while !extensions.is_empty() {
                let (extension, rest) = der(extensions, 0x30)?;
                extensions = rest;
                let (oid, after_oid) = der(extension, 0x06)?;
                // An optional "critical" flag, then the value.
                let (is_critical, after_flag) = match tlv(after_oid)? {
                    (0x01, flag, rest) => (flag != [0], rest),
                    _ => (false, after_oid),
                };
                let (value, _) = der(after_flag, 0x04)?;
                // Whoever wrote a critical extension wants a certificate
                // refused by those who do not understand it.
                if is_critical && !UNDERSTOOD.contains(&oid) && !ONLY_DESCRIBES.contains(&oid) {
                    return None;
                }
                match oid {
                    BASIC_CONSTRAINTS => {
                        let (mut constraints, _) = der(value, 0x30)?;
                        if let Some((flag, rest)) = der(constraints, 0x01) {
                            certificate.is_issuer = flag != [0];
                            constraints = rest;
                        }
                        if let Some((count, _)) = der(constraints, 0x02) {
                            let count = count.iter().try_fold(0usize, |count, byte| {
                                count.checked_mul(256)?.checked_add((*byte).into())
                            });
                            certificate.max_below = Some(count?);
                        }
                    }
                    // `keyCertSign` is the sixth bit.
                    KEY_USAGE => may_sign = bits(value)?.0.first()? & 0x04 != 0,
                    SUBJECT_KEY_IDENTIFIER => {
                        certificate.key_identifier = Some(der(value, 0x04)?.0)
                    }
                    AUTHORITY_KEY_IDENTIFIER => {
                        let (identifier, _) = der(value, 0x30)?;
                        certificate.issuer_key_identifier = der(identifier, 0x80).map(|(id, _)| id);
                    }
                    EXTENDED_KEY_USAGE => {
                        certificate.limits_usage = true;
                        let (mut usages, _) = der(value, 0x30)?;
                        while !usages.is_empty() {
                            let (usage, rest) = der(usages, 0x06)?;
                            certificate.names_ek_usage |= usage == EK_CERTIFICATE_USAGE;
                            usages = rest;
                        }
                    }
                    _ => {}
                }
            }
        }
        certificate.is_issuer &= may_sign;
        Some(certificate)
    }

    fn is_valid_at(&self, now: u64) -> bool {
        (self.not_before..=self.not_after).contains(&now)
    }

    /// Whether this one may issue certificates and has issued `other`, with
    /// `below` issuers between `other` and the chip. A root may issue
    /// whatever it says about itself: the node has chosen to trust it.
    fn has_signed(&self, other: &Certificate<'_>, below: usize, is_root: bool) -> bool {
        let is_named = other.issuer == self.subject
            || (other.issuer_key_identifier.is_some()
                && other.issuer_key_identifier == self.key_identifier);
        (self.is_issuer || is_root)
            && is_named
            // An issuer that is for something else is not one for chips.
            && (self.names_ek_usage || !self.limits_usage)
            && self.max_below.is_none_or(|max| below <= max)
            && webpki::ALL_VERIFICATION_ALGS.iter().any(|algorithm| {
                algorithm.signature_alg_id().as_ref() == other.signature_algorithm
                    && algorithm.public_key_alg_id().as_ref() == self.key_algorithm
                    && algorithm
                        .verify_signature(self.key, other.signed, other.signature)
                        .is_ok()
            })
    }
}

/// Splits a bit string without unused bits off the front.
fn bits(input: &[u8]) -> Option<(&[u8], &[u8])> {
    let (content, rest) = der(input, 0x03)?;
    match content.split_first()? {
        (0, content) => Some((content, rest)),
        // A key usage has unused bits, and the check reads its first byte.
        (1..=7, content) if content.len() <= 2 => Some((content, rest)),
        _ => None,
    }
}

/// Splits a time off the front, in seconds since the Unix epoch.
fn time(input: &[u8]) -> Option<(u64, &[u8])> {
    let (tag, text, rest) = tlv(input)?;
    let text = std::str::from_utf8(text).ok()?.strip_suffix('Z')?;
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let (year, text) = match (tag, text.len()) {
        // Two digits for the years 1950 to 2049.
        (0x17, 12) => {
            let year: u64 = text[..2].parse().ok()?;
            (
                if year < 50 { 2000 + year } else { 1900 + year },
                &text[2..],
            )
        }
        (0x18, 14) => (text[..4].parse().ok()?, &text[4..]),
        _ => return None,
    };
    let part = |at: usize| text[at..at + 2].parse::<u64>().ok();
    let (month, day, hour, minute, second) = (part(0)?, part(2)?, part(4)?, part(6)?, part(8)?);
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Days since 1970, counting years from March so that the leap day is
    // the last one of a year.
    let year = if month <= 2 { year - 1 } else { year };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = year * 365 + year / 4 - year / 100 + year / 400 + day_of_year - 719_468;
    Some((((days * 24 + hour) * 60 + minute) * 60 + second, rest))
}

/// Splits one DER value off the front, with its tag and length.
fn whole(input: &[u8]) -> Option<(&[u8], &[u8])> {
    let (_, _, rest) = tlv(input)?;
    Some(input.split_at(input.len() - rest.len()))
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

#[cfg(test)]
mod tests {
    use super::time;

    fn seconds(tag: u8, text: &str) -> Option<u64> {
        let der = [&[tag, text.len() as u8][..], text.as_bytes()].concat();
        time(&der).map(|(seconds, _)| seconds)
    }

    #[test]
    fn times_of_certificates_are_read() {
        assert_eq!(seconds(0x18, "19700101000000Z"), Some(0));
        assert_eq!(seconds(0x17, "000301000000Z"), Some(951_868_800));
        assert_eq!(seconds(0x18, "20240229120000Z"), Some(1_709_208_000));
        assert_eq!(seconds(0x17, "991231235959Z"), Some(946_684_799));
        // Manufacturers use this for "never".
        assert_eq!(seconds(0x18, "99991231235959Z"), Some(253_402_300_799));
        assert_eq!(seconds(0x18, "20240229120000"), None);
        assert_eq!(seconds(0x18, "20241329120000Z"), None);
        assert_eq!(seconds(0x17, "20240229120000Z"), None);
    }
}
