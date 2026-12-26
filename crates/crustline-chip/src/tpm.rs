//! The commands that the device check sends to a TPM 2.0 chip.
//!
//! Only what the check needs, in the form that has worked on a real chip:
//! keys are RSA 2048 under the storage root key, every authorization is the
//! empty password, and nothing stays in the chip after a command.

use std::fmt;

/// The storage root key, where Windows keeps it.
const STORAGE_ROOT: u32 = 0x8100_0001;
/// The RSA endorsement key, where Windows keeps it.
const ENDORSEMENT_KEY: u32 = 0x8101_0001;
/// The endorsement hierarchy, whose secret the policy of the endorsement
/// key asks for.
const ENDORSEMENT: u32 = 0x4000_000B;
const NULL: u32 = 0x4000_0007;
const PASSWORD: u32 = 0x4000_0009;

const NO_SESSIONS: u16 = 0x8001;
const SESSIONS: u16 = 0x8002;

const SHA256: u16 = 0x000B;
const RSASSA: u16 = 0x0014;

mod command {
    pub const ACTIVATE_CREDENTIAL: u32 = 0x147;
    pub const CERTIFY: u32 = 0x148;
    pub const POLICY_SECRET: u32 = 0x151;
    pub const CREATE: u32 = 0x153;
    pub const LOAD: u32 = 0x157;
    pub const SIGN: u32 = 0x15D;
    pub const FLUSH_CONTEXT: u32 = 0x165;
    pub const READ_PUBLIC: u32 = 0x173;
    pub const START_AUTH_SESSION: u32 = 0x176;
    pub const POLICY_GET_DIGEST: u32 = 0x189;
}

/// A restricted signing key: it signs only what the chip itself has made.
/// RSASSA with SHA-256.
pub const ATTESTATION_KEY: &[u8] = &[
    0x00, 0x01, // RSA
    0x00, 0x0B, // its name is a SHA-256 hash
    0x00, 0x05, 0x04, 0x72, // attributes
    0x00, 0x00, // no policy
    0x00, 0x10, // no symmetric cipher
    0x00, 0x14, 0x00, 0x0B, // RSASSA with SHA-256
    0x08, 0x00, // 2048 bits
    0x00, 0x00, 0x00, 0x00, // exponent 65537
    0x00, 0x00, // the chip fills in the modulus
];

/// A signing key for any message, with the scheme named at each signature.
pub const LOGIN_KEY: &[u8] = &[
    0x00, 0x01, // RSA
    0x00, 0x0B, // its name is a SHA-256 hash
    0x00, 0x04, 0x04, 0x72, // attributes
    0x00, 0x00, // no policy
    0x00, 0x10, // no symmetric cipher
    0x00, 0x10, // no fixed scheme
    0x08, 0x00, // 2048 bits
    0x00, 0x00, 0x00, 0x00, // exponent 65537
    0x00, 0x00, // the chip fills in the modulus
];

/// Carries one command to the chip and brings back its response.
pub trait Transport {
    fn submit(&mut self, command: &[u8]) -> Result<Vec<u8>, Error>;
}

impl<T: Transport + ?Sized> Transport for Box<T> {
    fn submit(&mut self, command: &[u8]) -> Result<Vec<u8>, Error> {
        (**self).submit(command)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The command did not reach the chip.
    Transport(String),
    /// The chip, or the system in front of it, refused the command.
    Refused { command: &'static str, code: u32 },
    /// The response is not what the command returns.
    Malformed(&'static str),
    /// The endorsement key does not have the policy that manufacturers give
    /// it, so this program does not know how to use it.
    UnknownPolicy,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(text) => write!(f, "cannot reach the chip: {text}"),
            Self::Refused { command, code } => {
                write!(f, "the chip refused {command} with code {code:#010x}")
            }
            Self::Malformed(command) => write!(f, "the chip gave a broken answer to {command}"),
            Self::UnknownPolicy => {
                f.write_str("the endorsement key of the chip has an unusual policy")
            }
        }
    }
}

impl std::error::Error for Error {}

/// A key that the chip has made. The private part is encrypted by the chip
/// and of no use anywhere else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    /// The public area (`TPMT_PUBLIC`).
    pub public: Vec<u8>,
    pub private: Vec<u8>,
}

/// A chip behind a transport.
pub struct Tpm<T> {
    transport: T,
}

impl<T: Transport> Tpm<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// Makes a key from one of the templates of this module. Takes seconds.
    pub fn create(&mut self, template: &[u8]) -> Result<Key, Error> {
        let mut body = handle(STORAGE_ROOT);
        body.extend(authorization(&[password()]));
        // No secret of its own and no data to seal.
        body.extend([0x00, 0x04, 0x00, 0x00, 0x00, 0x00]);
        body.extend(sized(template));
        // No outside information, and no register values to remember.
        body.extend([0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        let answer = self.send("Create", SESSIONS, command::CREATE, &body)?;
        let mut answer = Reader::new("Create", &answer);
        answer.u32()?;
        let private = answer.sized()?.to_vec();
        let public = answer.sized()?.to_vec();
        Ok(Key { public, private })
    }

    /// The statement of `signer` that `key` lives in this chip, in answer to
    /// `nonce`, and the signature of the statement.
    pub fn certify(
        &mut self,
        key: &Key,
        signer: &Key,
        nonce: &[u8],
    ) -> Result<(Vec<u8>, Vec<u8>), Error> {
        self.with(key, |tpm, key| {
            tpm.with(signer, |tpm, signer| {
                let mut body = handle(key);
                body.extend(handle(signer));
                body.extend(authorization(&[password(), password()]));
                body.extend(sized(nonce));
                // The scheme of the signer.
                body.extend([0x00, 0x10]);
                let answer = tpm.send("Certify", SESSIONS, command::CERTIFY, &body)?;
                let mut answer = Reader::new("Certify", &answer);
                answer.u32()?;
                let statement = answer.sized()?.to_vec();
                Ok((statement, answer.signature()?))
            })
        })
    }

    /// Signs a SHA-256 digest with RSASSA-PKCS1-v1_5.
    pub fn sign(&mut self, key: &Key, digest: &[u8; 32]) -> Result<Vec<u8>, Error> {
        self.with(key, |tpm, key| {
            let mut body = handle(key);
            body.extend(authorization(&[password()]));
            body.extend(sized(digest));
            body.extend(RSASSA.to_be_bytes());
            body.extend(SHA256.to_be_bytes());
            // The chip did not make the digest, so there is no ticket for it.
            body.extend([0x80, 0x24]);
            body.extend(handle(NULL));
            body.extend([0x00, 0x00]);
            let answer = tpm.send("Sign", SESSIONS, command::SIGN, &body)?;
            let mut answer = Reader::new("Sign", &answer);
            answer.u32()?;
            answer.signature()
        })
    }

    /// Unwraps the secret that a server wrapped for the endorsement key of
    /// this chip and for `key`. The two parts of the challenge are as the
    /// server sends them: `TPM2B_ID_OBJECT` and `TPM2B_ENCRYPTED_SECRET`.
    ///
    /// Windows lets only the system and administrators do this.
    pub fn activate(
        &mut self,
        key: &Key,
        id_object: &[u8],
        encrypted_secret: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let endorsement = self.send(
            "ReadPublic",
            NO_SESSIONS,
            command::READ_PUBLIC,
            &handle(ENDORSEMENT_KEY),
        )?;
        let area = Reader::new("ReadPublic", &endorsement).sized()?;
        let mut area = Reader::new("ReadPublic", area);
        area.u16()?;
        let name_hash = area.u16()?;
        area.u32()?;
        let policy = area.sized()?.to_vec();

        self.with(key, |tpm, key| {
            let session = tpm.start_policy_session(name_hash)?;
            let secret = tpm.activate_in(session, &policy, key, id_object, encrypted_secret);
            tpm.flush(session);
            secret
        })
    }

    fn start_policy_session(&mut self, hash: u16) -> Result<u32, Error> {
        let mut nonce = [0; 32];
        getrandom::fill(&mut nonce).map_err(|error| Error::Transport(error.to_string()))?;
        // No key for a salt and nothing to bind to.
        let mut body = handle(NULL);
        body.extend(handle(NULL));
        body.extend(sized(&nonce));
        // No salt, a policy session, no encryption of parameters.
        body.extend([0x00, 0x00, 0x01, 0x00, 0x10]);
        body.extend(hash.to_be_bytes());
        let answer = self.send(
            "StartAuthSession",
            NO_SESSIONS,
            command::START_AUTH_SESSION,
            &body,
        )?;
        Reader::new("StartAuthSession", &answer).u32()
    }

    fn activate_in(
        &mut self,
        session: u32,
        policy: &[u8],
        key: u32,
        id_object: &[u8],
        encrypted_secret: &[u8],
    ) -> Result<Vec<u8>, Error> {
        // The policy of an endorsement key: whoever knows the secret of the
        // endorsement hierarchy may use it.
        let mut body = handle(ENDORSEMENT);
        body.extend(handle(session));
        body.extend(authorization(&[password()]));
        // No nonce, no command to bind to, no reference, no expiry.
        body.extend([0; 10]);
        self.send("PolicySecret", SESSIONS, command::POLICY_SECRET, &body)?;

        let answer = self.send(
            "PolicyGetDigest",
            NO_SESSIONS,
            command::POLICY_GET_DIGEST,
            &handle(session),
        )?;
        if Reader::new("PolicyGetDigest", &answer).sized()? != policy {
            return Err(Error::UnknownPolicy);
        }

        let mut body = handle(key);
        body.extend(handle(ENDORSEMENT_KEY));
        let mut policy_session = handle(session);
        // No nonce, the session goes on, no proof of a secret.
        policy_session.extend([0x00, 0x00, 0x01, 0x00, 0x00]);
        body.extend(authorization(&[password(), policy_session]));
        // Both come from the server with their lengths in front.
        body.extend(id_object);
        body.extend(encrypted_secret);
        let name = "ActivateCredential";
        let answer = self.send(name, SESSIONS, command::ACTIVATE_CREDENTIAL, &body)?;
        let mut answer = Reader::new(name, &answer);
        answer.u32()?;
        Ok(answer.sized()?.to_vec())
    }

    /// Loads `key` for the time of `action`.
    fn with<R>(
        &mut self,
        key: &Key,
        action: impl FnOnce(&mut Self, u32) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let loaded = self.load(key)?;
        let result = action(self, loaded);
        self.flush(loaded);
        result
    }

    /// Fails if the key is not one of this chip.
    pub fn load(&mut self, key: &Key) -> Result<u32, Error> {
        let mut body = handle(STORAGE_ROOT);
        body.extend(authorization(&[password()]));
        body.extend(sized(&key.private));
        body.extend(sized(&key.public));
        let answer = self.send("Load", SESSIONS, command::LOAD, &body)?;
        Reader::new("Load", &answer).u32()
    }

    /// Takes a loaded key or a session out of the chip again.
    pub fn flush(&mut self, loaded: u32) {
        // Nothing can be done about a failure, and Windows clears up when
        // the connection to the chip ends.
        let _ = self.send(
            "FlushContext",
            NO_SESSIONS,
            command::FLUSH_CONTEXT,
            &handle(loaded),
        );
    }

    /// Returns what follows the header of the response.
    fn send(
        &mut self,
        name: &'static str,
        tag: u16,
        code: u32,
        body: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let size = u32::try_from(body.len() + 10).map_err(|_| Error::Malformed(name))?;
        let mut command = tag.to_be_bytes().to_vec();
        command.extend(size.to_be_bytes());
        command.extend(code.to_be_bytes());
        command.extend(body);
        let response = self.transport.submit(&command)?;
        let mut header = Reader::new(name, &response);
        header.u16()?;
        let size = header.u32()? as usize;
        let code = header.u32()?;
        if code != 0 {
            return Err(Error::Refused {
                command: name,
                code,
            });
        }
        response
            .get(10..size)
            .map(<[u8]>::to_vec)
            .ok_or(Error::Malformed(name))
    }
}

fn handle(handle: u32) -> Vec<u8> {
    handle.to_be_bytes().to_vec()
}

/// A field with its length in front (`TPM2B`).
fn sized(bytes: &[u8]) -> Vec<u8> {
    let len = u16::try_from(bytes.len()).expect("fields of a command are short");
    let mut field = len.to_be_bytes().to_vec();
    field.extend(bytes);
    field
}

/// The empty password: no nonce, no attributes, no secret.
fn password() -> Vec<u8> {
    let mut session = handle(PASSWORD);
    session.extend([0; 5]);
    session
}

fn authorization(sessions: &[Vec<u8>]) -> Vec<u8> {
    let sessions = sessions.concat();
    let mut area = (sessions.len() as u32).to_be_bytes().to_vec();
    area.extend(sessions);
    area
}

/// Reads the fields of a response of the named command.
pub(crate) struct Reader<'a> {
    command: &'static str,
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    pub(crate) fn new(command: &'static str, bytes: &'a [u8]) -> Self {
        Self {
            command,
            rest: bytes,
        }
    }

    pub(crate) fn bytes(&mut self, len: usize) -> Result<&'a [u8], Error> {
        let (bytes, rest) = self
            .rest
            .split_at_checked(len)
            .ok_or(Error::Malformed(self.command))?;
        self.rest = rest;
        Ok(bytes)
    }

    pub(crate) fn u16(&mut self) -> Result<u16, Error> {
        let bytes = self.bytes(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    pub(crate) fn u32(&mut self) -> Result<u32, Error> {
        let bytes = self.bytes(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    pub(crate) fn sized(&mut self) -> Result<&'a [u8], Error> {
        let len = self.u16()?;
        self.bytes(len.into())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    /// An RSASSA signature with SHA-256 (`TPMT_SIGNATURE`).
    fn signature(&mut self) -> Result<Vec<u8>, Error> {
        if (self.u16()?, self.u16()?) != (RSASSA, SHA256) {
            return Err(Error::Malformed(self.command));
        }
        Ok(self.sized()?.to_vec())
    }
}
