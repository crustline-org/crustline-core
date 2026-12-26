//! The one thing that a player's program cannot ask of the chip itself.
//!
//! Windows lets only the system and administrators unwrap a secret that was
//! wrapped for the endorsement key. A service that runs as the system does
//! it for the programs of the people who use the computer, and does nothing
//! else. This is what the two say to each other.
//!
//! A request is one byte with the version, then four fields: the public and
//! the private part of the attestation key, and the two parts of the
//! challenge of the server. An answer is one byte, 0 or 1, and one field:
//! the secret, or what went wrong. Each field has its length in front, as
//! two bytes, the higher one first.

use anyhow::{Result, bail, ensure};

use crate::tpm::{Key, Reader, Tpm, Transport};

const VERSION: u8 = 1;
/// More than any request or answer needs.
pub const MAX_BYTES: usize = 8 * 1024;

/// Does this for the programs of this computer. See the module.
pub trait Activator {
    fn activate(&self, key: &Key, id_object: &[u8], encrypted_secret: &[u8]) -> Result<Vec<u8>>;
}

pub fn request(key: &Key, id_object: &[u8], encrypted_secret: &[u8]) -> Result<Vec<u8>> {
    let mut request = vec![VERSION];
    for field in [&key.public, &key.private, id_object, encrypted_secret] {
        push(&mut request, field)?;
    }
    ensure!(request.len() <= MAX_BYTES, "the challenge is too long");
    Ok(request)
}

/// How many bytes the message has that starts with `bytes`: a request if
/// `fields` is 4, an answer if it is 1. `None` as long as that is not known.
pub fn len(bytes: &[u8], fields: usize) -> Option<usize> {
    let mut len = 1;
    for _ in 0..fields {
        let field = bytes.get(len..len + 2)?;
        len += 2 + usize::from(u16::from_be_bytes([field[0], field[1]]));
    }
    Some(len)
}

/// What the service says to `request`.
pub fn answer<T: Transport>(tpm: &mut Tpm<T>, request: &[u8]) -> Vec<u8> {
    match unwrap(tpm, request) {
        Ok(secret) => {
            let mut answer = vec![0];
            push(&mut answer, &secret).expect("a secret is short");
            answer
        }
        Err(error) => refusal(&error),
    }
}

/// The answer of a service that cannot do what it was asked.
pub fn refusal(error: &anyhow::Error) -> Vec<u8> {
    let text = format!("{error:#}");
    let text = text.as_bytes();
    let mut answer = vec![1];
    push(&mut answer, &text[..text.len().min(1024)]).expect("the text is short now");
    answer
}

fn unwrap<T: Transport>(tpm: &mut Tpm<T>, request: &[u8]) -> Result<Vec<u8>> {
    let malformed = || anyhow::anyhow!("the request is malformed");
    let (version, fields) = request.split_first().ok_or_else(malformed)?;
    ensure!(
        *version == VERSION,
        "the request is of version {version}, and this service knows only version {VERSION}"
    );
    let mut fields = Reader::new("", fields);
    let mut next = || -> Result<Vec<u8>> { Ok(fields.sized().map_err(|_| malformed())?.to_vec()) };
    let key = Key {
        public: next()?,
        private: next()?,
    };
    let (id_object, encrypted_secret) = (next()?, next()?);
    ensure!(fields.is_empty(), malformed());
    Ok(tpm.activate(&key, &id_object, &encrypted_secret)?)
}

/// The secret in an answer of the service.
pub fn secret(answer: &[u8]) -> Result<Vec<u8>> {
    let malformed = "the answer of the service is malformed";
    let Some((kind, field)) = answer.split_first() else {
        bail!(malformed);
    };
    let mut field = Reader::new("", field);
    let Ok(content) = field.sized() else {
        bail!(malformed);
    };
    ensure!(field.is_empty(), malformed);
    match kind {
        0 => Ok(content.to_vec()),
        1 => bail!("{}", String::from_utf8_lossy(content)),
        _ => bail!(malformed),
    }
}

fn push(message: &mut Vec<u8>, field: &[u8]) -> Result<()> {
    let Ok(len) = u16::try_from(field.len()) else {
        bail!("a part of the challenge is too long");
    };
    message.extend(len.to_be_bytes());
    message.extend(field);
    Ok(())
}
