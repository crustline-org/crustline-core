//! The chip of this computer, as a sign-in uses it.

use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

use crate::activation::Activator;
use crate::tpm::{self, ATTESTATION_KEY, Key, LOGIN_KEY, Reader, Tpm, Transport};

type Certificates = dyn Fn() -> Result<Vec<Vec<u8>>> + Send + Sync;

/// The chip of this computer, with the two keys that this person has in it.
///
/// The keys are files in a directory of the person. They are of no use on
/// another computer, because the chip has encrypted them for itself. If the
/// chip does not take a key any more, for example after it was reset, a new
/// one is made, and the servers ask the computer to enroll again.
pub struct Chip {
    tpm: Mutex<Tpm<Box<dyn Transport + Send>>>,
    activator: Box<dyn Activator + Send + Sync>,
    certificates: Box<Certificates>,
    keys: PathBuf,
}

impl Chip {
    /// `certificates` returns the certificate of the endorsement key and
    /// those between it and the root of the manufacturer. `keys` is the
    /// directory for the keys.
    pub fn new(
        transport: Box<dyn Transport + Send>,
        activator: Box<dyn Activator + Send + Sync>,
        certificates: Box<Certificates>,
        keys: PathBuf,
    ) -> Self {
        Self {
            tpm: Mutex::new(Tpm::new(transport)),
            activator,
            certificates,
            keys,
        }
    }

    /// The chip of this computer. Fails if it has none that Windows offers
    /// as TPM 2.0.
    #[cfg(windows)]
    pub fn of_this_computer(keys: PathBuf) -> Result<Self> {
        use crate::windows;

        Ok(Self::new(
            Box::new(windows::tbs::Connection::open()?),
            Box::new(windows::pipe::Service),
            Box::new(windows::certificates::of_endorsement_key),
            keys,
        ))
    }

    /// The certificate of the endorsement key, then the certificates between
    /// it and the root of the manufacturer, all in DER form.
    pub fn certificates(&self) -> Result<Vec<Vec<u8>>> {
        (self.certificates)()
    }

    /// The public area of the attestation key. The first call takes seconds.
    pub fn attestation_key(&self) -> Result<Vec<u8>> {
        Ok(self.key(&ATTESTATION)?.public)
    }

    /// Unwraps the secret that a server wrapped for this chip and its
    /// attestation key. This needs the service.
    pub fn activate(&self, id_object: &[u8], encrypted_secret: &[u8]) -> Result<Vec<u8>> {
        let key = self.key(&ATTESTATION)?;
        self.activator.activate(&key, id_object, encrypted_secret)
    }

    /// The public area of the login key. The first call takes seconds.
    pub fn login_key(&self) -> Result<Vec<u8>> {
        Ok(self.key(&LOGIN)?.public)
    }

    /// The statement of the attestation key that the login key lives in this
    /// chip, in answer to `nonce`, and the signature of the statement.
    pub fn certify_login_key(&self, nonce: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
        let (login, attestation) = (self.key(&LOGIN)?, self.key(&ATTESTATION)?);
        Ok(self.tpm().certify(&login, &attestation, nonce)?)
    }

    /// Signs with the login key: RSASSA-PKCS1-v1_5 with SHA-256.
    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>> {
        let key = self.key(&LOGIN)?;
        Ok(self.tpm().sign(&key, &Sha256::digest(message).into())?)
    }

    fn tpm(&self) -> std::sync::MutexGuard<'_, Tpm<Box<dyn Transport + Send>>> {
        // A panic leaves nothing half done in the chip.
        self.tpm.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The key of that kind, made now if there is none that the chip takes.
    fn key(&self, kind: &Kind) -> Result<Key> {
        let path = self.keys.join(kind.file);
        let mut tpm = self.tpm();
        if let Some(key) = read(&path)? {
            match tpm.load(&key) {
                Ok(loaded) => {
                    tpm.flush(loaded);
                    return Ok(key);
                }
                // The key is of another chip, or of this one before a reset.
                Err(tpm::Error::Refused { .. }) => {}
                Err(error) => return Err(error.into()),
            }
        }
        let key = tpm.create(kind.template)?;
        fs::create_dir_all(&self.keys)
            .and_then(|()| fs::write(&path, [field(&key.public), field(&key.private)].concat()))
            .with_context(|| format!("cannot write {}", path.display()))?;
        Ok(key)
    }
}

struct Kind {
    file: &'static str,
    template: &'static [u8],
}

const ATTESTATION: Kind = Kind {
    file: "attestation.key",
    template: ATTESTATION_KEY,
};
const LOGIN: Kind = Kind {
    file: "login.key",
    template: LOGIN_KEY,
};

/// `None` if there is no such file, or if it is not a key.
fn read(path: &std::path::Path) -> Result<Option<Key>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    let mut fields = Reader::new("", &bytes);
    let (Ok(public), Ok(private)) = (fields.sized(), fields.sized()) else {
        return Ok(None);
    };
    Ok(fields.is_empty().then(|| Key {
        public: public.to_vec(),
        private: private.to_vec(),
    }))
}

fn field(bytes: &[u8]) -> Vec<u8> {
    let len = u16::try_from(bytes.len()).expect("the parts of a key are short");
    let mut field = len.to_be_bytes().to_vec();
    field.extend(bytes);
    field
}
