//! A stand-in for a chip behind Windows: it answers the commands of the
//! device check, and refuses to unwrap a secret for anybody but the system.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crustline_chip::tpm::{Error, Transport};
use crustline_device::software::{Chip, name_of, new_key, statement};
use crustline_device::{Challenge, EndorsementKey};
use rsa::pkcs1::{DecodeRsaPrivateKey as _, EncodeRsaPrivateKey as _};
use rsa::traits::PublicKeyParts as _;
use rsa::{Pkcs1v15Sign, PrivateKey};
use sha2::Sha256;

/// `TPM_E_COMMAND_BLOCKED`
const BLOCKED: u32 = 0x8028_0400;
const INTEGRITY: u32 = 0x9F;
const BAD_HANDLE: u32 = 0x18B;
/// `TPM_RC_SIZE`
const BAD_SIZE: u32 = 0x95;
const BAD_KEY: u32 = 0x1DF;
/// What `PolicySecret` for the endorsement hierarchy leaves in a session.
const POLICY: [u8; 32] = [
    0x83, 0x71, 0x97, 0x67, 0x44, 0x84, 0xB3, 0xF8, 0x1A, 0x90, 0xCC, 0x8D, 0x46, 0xA5, 0xD7, 0x24,
    0xFD, 0x52, 0xD7, 0x6E, 0x06, 0x52, 0x0B, 0x64, 0xF2, 0xA1, 0xDA, 0x1B, 0x33, 0x14, 0x69, 0xAA,
];

#[derive(Clone, Copy, PartialEq)]
pub enum Access {
    Person,
    System,
}

pub struct StandIn {
    endorsement: PrivateKey,
    /// The private parts of its keys carry this, so that it knows them.
    mark: [u8; 8],
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    next: u32,
    keys: HashMap<u32, (PrivateKey, Vec<u8>)>,
    /// Whether the policy of the endorsement key is fulfilled in it.
    sessions: HashMap<u32, bool>,
    made: usize,
}

pub struct Connection(Arc<StandIn>, Access);

impl StandIn {
    pub fn new() -> Self {
        let mut mark = [0; 8];
        getrandom::fill(&mut mark).unwrap();
        Self {
            endorsement: new_key(),
            mark,
            state: Mutex::default(),
        }
    }

    pub fn connect(self: &Arc<Self>, access: Access) -> Connection {
        Connection(self.clone(), access)
    }

    pub fn endorsement_key(&self) -> EndorsementKey {
        EndorsementKey::from_rsa(&self.endorsement.n().to_be_bytes(), 65_537).unwrap()
    }

    /// Loaded keys and sessions that nobody has taken out again.
    pub fn left_in_the_chip(&self) -> usize {
        let state = self.state.lock().unwrap();
        state.keys.len() + state.sessions.len()
    }

    pub fn keys_made(&self) -> usize {
        self.state.lock().unwrap().made
    }

    /// The parameters of the response, or the code of the refusal.
    fn answer(&self, access: Access, code: u32, body: &mut Fields) -> Result<Vec<u8>, u32> {
        let mut state = self.state.lock().unwrap();
        match code {
            // ReadPublic of the endorsement key
            0x173 => {
                assert_eq!(body.u32(), 0x8101_0001);
                let mut area = vec![0x00, 0x01, 0x00, 0x0B, 0x00, 0x03, 0x00, 0xB2];
                area.extend(sized(&POLICY));
                area.extend([0x00, 0x06, 0x00, 0x80, 0x00, 0x43, 0x00, 0x10, 0x08, 0x00]);
                area.extend([0; 4]);
                area.extend(sized(&self.endorsement.n().to_be_bytes()));
                Ok([sized(&area), sized(&name_of(&area)), sized(&[])].concat())
            }
            // Create
            0x153 => {
                assert_eq!(body.u32(), 0x8100_0001);
                body.authorization(1);
                assert_eq!(body.sized(), [0, 0, 0, 0]);
                let template = body.sized();
                assert_eq!(body.rest(), [0; 6]);
                let key = new_key();
                state.made += 1;
                let (fixed, unique) = template.split_at(template.len() - 2);
                assert_eq!(unique, [0, 0]);
                let public = [fixed, &sized(&key.n().to_be_bytes())].concat();
                let private = [&self.mark[..], key.to_pkcs1_der().unwrap().as_bytes()].concat();
                let mut answer = [sized(&private), sized(&public)].concat();
                // Where the key was made, a hash of that and a ticket.
                answer.extend([0; 12]);
                Ok(parameters(&answer))
            }
            // Load
            0x157 => {
                assert_eq!(body.u32(), 0x8100_0001);
                body.authorization(1);
                let (private, public) = (body.sized(), body.sized());
                let key = private
                    .strip_prefix(&self.mark)
                    .and_then(|der| PrivateKey::from_pkcs1_der(der).ok())
                    .ok_or(BAD_KEY)?;
                state.next += 1;
                let handle = 0x8000_0000 | state.next;
                let name = sized(&name_of(&public));
                state.keys.insert(handle, (key, public));
                Ok([handle.to_be_bytes().to_vec(), parameters(&name)].concat())
            }
            // StartAuthSession
            0x176 => {
                assert_eq!((body.u32(), body.u32()), (0x4000_0007, 0x4000_0007));
                assert_eq!(body.sized().len(), 32);
                assert_eq!(body.rest(), [0x00, 0x00, 0x01, 0x00, 0x10, 0x00, 0x0B]);
                state.next += 1;
                let handle = 0x0300_0000 | state.next;
                state.sessions.insert(handle, false);
                Ok([handle.to_be_bytes().to_vec(), sized(&[1; 32])].concat())
            }
            // PolicySecret
            0x151 => {
                assert_eq!(body.u32(), 0x4000_000B);
                let session = body.u32();
                body.authorization(1);
                assert_eq!(body.rest(), [0; 10]);
                *state.sessions.get_mut(&session).ok_or(BAD_HANDLE)? = true;
                Ok(parameters(&[0; 8]))
            }
            // PolicyGetDigest
            0x189 => {
                let fulfilled = *state.sessions.get(&body.u32()).ok_or(BAD_HANDLE)?;
                Ok(sized(if fulfilled { &POLICY } else { &[0; 32] }))
            }
            // ActivateCredential
            0x147 => {
                let key = body.u32();
                assert_eq!(body.u32(), 0x8101_0001);
                let sessions = body.authorization(2);
                let session = u32::from_be_bytes(sessions[9..13].try_into().unwrap());
                assert_eq!(sessions[13..], [0x00, 0x00, 0x01, 0x00, 0x00]);
                assert_eq!(state.sessions.get(&session), Some(&true));
                if access != Access::System {
                    return Err(BLOCKED);
                }
                let (key, public) = state.keys.get(&key).ok_or(BAD_HANDLE)?;
                // A chip reads two fields with their lengths, and nothing
                // may follow them.
                let challenge = Challenge {
                    id_object: body.whole_sized().ok_or(BAD_SIZE)?,
                    encrypted_secret: body.whole_sized().ok_or(BAD_SIZE)?,
                };
                if !body.rest().is_empty() {
                    return Err(BAD_SIZE);
                }
                let chip = Chip {
                    endorsement: self.endorsement.clone(),
                    attestation: key.clone(),
                    login: key.clone(),
                };
                let secret = chip.activate(&name_of(public), &challenge);
                Ok(parameters(&sized(&secret.ok_or(INTEGRITY)?)))
            }
            // Certify
            0x148 => {
                let (key, signer) = (body.u32(), body.u32());
                body.authorization(2);
                let nonce = body.sized();
                assert_eq!(body.rest(), [0x00, 0x10]);
                let (_, certified) = state.keys.get(&key).ok_or(BAD_HANDLE)?;
                let (signer, _) = state.keys.get(&signer).ok_or(BAD_HANDLE)?;
                let statement = statement(0xFF54_4347, 0x8017, &nonce, &name_of(certified));
                let signature = sign(signer, &<Sha256 as sha2::Digest>::digest(&statement));
                Ok(parameters(&[sized(&statement), signature].concat()))
            }
            // Sign
            0x15D => {
                let key = body.u32();
                body.authorization(1);
                let digest = body.sized();
                assert_eq!(
                    body.rest(),
                    [
                        0x00, 0x14, 0x00, 0x0B, 0x80, 0x24, 0x40, 0x00, 0x00, 0x07, 0x00, 0x00
                    ]
                );
                let (key, _) = state.keys.get(&key).ok_or(BAD_HANDLE)?;
                Ok(parameters(&sign(key, &digest)))
            }
            // FlushContext
            0x165 => {
                let handle = body.u32();
                let known = state.keys.remove(&handle).is_some()
                    || state.sessions.remove(&handle).is_some();
                if known {
                    Ok(Vec::new())
                } else {
                    Err(BAD_HANDLE)
                }
            }
            other => panic!("the device check has no use for command {other:#x}"),
        }
    }
}

impl Transport for Connection {
    fn submit(&mut self, command: &[u8]) -> Result<Vec<u8>, Error> {
        let mut fields = Fields(command.to_vec());
        let tag = fields.u16();
        assert_eq!(fields.u32() as usize, command.len());
        let code = fields.u32();
        let (tag, code, body) = match self.0.answer(self.1, code, &mut fields) {
            Ok(body) => (tag, 0, body),
            Err(code) => (0x8001, code, Vec::new()),
        };
        // After the parameters, a chip acknowledges each session.
        let sessions = if tag == 0x8002 { 5 } else { 0 };
        let mut response = tag.to_be_bytes().to_vec();
        response.extend((10 + body.len() as u32 + sessions).to_be_bytes());
        response.extend(code.to_be_bytes());
        response.extend(body);
        response.extend(vec![0; sessions as usize]);
        Ok(response)
    }
}

/// The fields of a command, taken from its start.
struct Fields(Vec<u8>);

impl Fields {
    fn take(&mut self, len: usize) -> Vec<u8> {
        let rest = self.0.split_off(len);
        std::mem::replace(&mut self.0, rest)
    }

    fn u16(&mut self) -> u16 {
        u16::from_be_bytes(self.take(2).try_into().unwrap())
    }

    fn u32(&mut self) -> u32 {
        u32::from_be_bytes(self.take(4).try_into().unwrap())
    }

    fn sized(&mut self) -> Vec<u8> {
        let len = self.u16();
        self.take(len.into())
    }

    /// A field together with its length, if it is all there.
    fn whole_sized(&mut self) -> Option<Vec<u8>> {
        let len = 2 + usize::from(u16::from_be_bytes([*self.0.first()?, *self.0.get(1)?]));
        (len <= self.0.len()).then(|| self.take(len))
    }

    fn rest(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.0)
    }

    /// The sessions of a command, of which the first one is the empty
    /// password.
    fn authorization(&mut self, sessions: usize) -> Vec<u8> {
        let len = self.u32() as usize;
        assert_eq!(len, 9 * sessions);
        let area = self.take(len);
        assert_eq!(area[..9], [0x40, 0x00, 0x00, 0x09, 0, 0, 0, 0, 0]);
        area
    }
}

fn sized(bytes: &[u8]) -> Vec<u8> {
    [&(bytes.len() as u16).to_be_bytes()[..], bytes].concat()
}

/// The parameters of a response to a command with sessions.
fn parameters(bytes: &[u8]) -> Vec<u8> {
    [&(bytes.len() as u32).to_be_bytes()[..], bytes].concat()
}

/// An RSASSA signature with SHA-256 (`TPMT_SIGNATURE`).
fn sign(key: &PrivateKey, digest: &[u8]) -> Vec<u8> {
    let signature = key.sign(Pkcs1v15Sign::new::<Sha256>(), digest).unwrap();
    [vec![0x00, 0x14, 0x00, 0x0B], sized(&signature)].concat()
}
