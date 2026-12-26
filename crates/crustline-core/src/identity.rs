//! Keys, delegations and identity state of CRUST-2.

use std::collections::BTreeMap;

use ed25519_dalek::SigningKey;
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::cbor::Value;
use crate::phrase::Entropy;
use crate::record::{
    Body, DELEGATION, Draft, FieldReader, INCEPTION, MAX_SECONDS, Network, Record, RecordHash,
    Signer, SubjectId,
};
use crate::signature::PublicKey;
use crate::{Code, DELTA_MS};

/// The longest validity of a delegation, in seconds.
pub const D_MAX: u64 = 400 * 86_400;
/// The largest number of slots this implementation keeps for one identity.
pub const MAX_SLOTS: usize = 16;
/// The slot of the working key of a node or a Hub.
pub const NODE_SLOT: &str = "node";
/// The capability needed to sign every record other than `id.*`.
pub const ANNOUNCE: &str = "announce";
/// Permits proving that a network connection ends at the subject.
pub const ENDPOINT: &str = "endpoint";

/// The keys derived from a phrase. Erased from memory when dropped.
pub struct RootKeys {
    idx: u32,
    root: SigningKey,
    next_root_pub: PublicKey,
}

impl RootKeys {
    pub fn derive(entropy: &Entropy, idx: u32) -> Self {
        let next = derive_key(entropy, b"crustline/root-next", idx);
        Self {
            idx,
            root: derive_key(entropy, b"crustline/root", idx),
            next_root_pub: PublicKey::ed25519(&next.verifying_key()),
        }
    }

    pub fn root_pub(&self) -> PublicKey {
        PublicKey::ed25519(&self.root.verifying_key())
    }

    pub fn next_root_pub(&self) -> PublicKey {
        self.next_root_pub.clone()
    }

    pub fn inception(&self, network: Network) -> Record {
        let commit = Sha256::digest(self.next_root_pub.as_bytes());
        let body = Value::fields([
            (0, Value::Bytes(self.root_pub().as_bytes().to_vec())),
            (1, Value::Uint(self.idx.into())),
            (2, Value::Bytes(commit.to_vec())),
        ]);
        self.identity_draft(network, INCEPTION, SubjectId([0; 32]), body)
            .sign(&self.root)
            .expect("an inception built from keys is well formed")
    }

    /// Issues a delegation. `ts` is the signing time in milliseconds.
    pub fn delegate(
        &self,
        network: Network,
        ts: u64,
        delegation: &NewDelegation,
    ) -> Result<Record, Code> {
        let key = delegation.key.as_ref();
        let caps = delegation.caps.iter().map(Value::text).collect();
        let body = Value::fields([
            (0, Value::Uint(delegation.generation)),
            (
                1,
                key.map_or(Value::Null, |key| Value::Bytes(key.as_bytes().to_vec())),
            ),
            (2, Value::Array(caps)),
            (3, Value::Uint(delegation.not_before)),
            (4, Value::Uint(delegation.not_after)),
        ]);
        let subject = self.inception(network).subject_id();
        let mut draft = self.identity_draft(network, DELEGATION, subject, body);
        draft.tag = delegation.slot.clone().into_bytes();
        draft.ts = ts;
        draft.expires = delegation.not_after.saturating_mul(1000);
        draft.sign(&self.root)
    }

    fn identity_draft(
        &self,
        network: Network,
        kind: &str,
        subject: SubjectId,
        body: Value,
    ) -> Draft {
        Draft {
            network,
            kind: kind.to_owned(),
            subject,
            tag: Vec::new(),
            ts: 0,
            expires: 0,
            deleted: false,
            signer: Signer::Root,
            must: Vec::new(),
            body,
        }
    }
}

fn derive_key(entropy: &Entropy, label: &[u8], idx: u32) -> SigningKey {
    let info = [label, &idx.to_be_bytes()].concat();
    let mut seed = Zeroizing::new([0; 32]);
    Hkdf::<Sha256>::new(None, entropy.as_bytes())
        .expand(&info, seed.as_mut_slice())
        .expect("32 bytes is a permitted length");
    SigningKey::from_bytes(&seed)
}

/// What to put into a new delegation. Times are in Unix seconds.
#[derive(Clone, Debug)]
pub struct NewDelegation {
    pub slot: String,
    pub generation: u64,
    /// `None` revokes the slot. `caps` must then be empty.
    pub key: Option<PublicKey>,
    pub caps: Vec<String>,
    pub not_before: u64,
    pub not_after: u64,
}

#[derive(Clone)]
pub(crate) struct InceptionBody {
    root_pub: PublicKey,
}

impl InceptionBody {
    pub(crate) fn read(fields: Vec<(Value, Value)>) -> Option<Self> {
        let mut fields = FieldReader::new(fields);
        let root_pub = fields.bytes(0)?;
        fields.uint(1, u32::MAX.into())?;
        let next_commit = fields.bytes(2)?;
        let is_valid = root_pub.len() == 33 && next_commit.len() == 32 && fields.is_empty();
        is_valid.then_some(())?;
        PublicKey::from_bytes(&root_pub).map(|root_pub| Self { root_pub })
    }
}

#[derive(Clone)]
pub(crate) struct DelegationBody {
    slot: String,
    generation: u64,
    key: Option<PublicKey>,
    caps: Vec<String>,
    not_before: u64,
    pub(crate) not_after: u64,
}

impl DelegationBody {
    pub(crate) fn read(slot: String, fields: Vec<(Value, Value)>) -> Option<Self> {
        let mut fields = FieldReader::new(fields);
        let body = Self {
            slot,
            generation: fields.uint(0, MAX_SECONDS)?,
            key: match fields.next(1)? {
                Value::Null => None,
                Value::Bytes(key) => Some(PublicKey::from_bytes(&key)?),
                _ => return None,
            },
            caps: fields.names(2, 32)?,
            not_before: fields.uint(3, MAX_SECONDS)?,
            not_after: fields.uint(4, MAX_SECONDS)?,
        };
        let is_valid = body.not_before <= body.not_after
            && body.not_after <= body.generation + D_MAX
            && (body.key.is_some() || body.caps.is_empty());
        is_valid.then_some(body)
    }
}

/// What accepting a delegation changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    /// The delegation was already known.
    Duplicate,
    /// The delegation is now the current one of its slot. Records of the slot
    /// signed under an earlier generation are no longer valid.
    Current,
}

struct Known {
    hash: RecordHash,
    body: DelegationBody,
}

/// The state of one identity.
///
/// It depends only on the set of delegations applied, not on their order.
pub struct Identity {
    root: [u8; 32],
    /// For each slot, the delegations of the greatest generation: one, or the
    /// two with the lowest hashes if the slot is disputed.
    slots: BTreeMap<String, Vec<Known>>,
}

impl Identity {
    /// Verifies an inception and starts an identity without slots.
    pub fn from_inception(inception: &Record) -> Result<Self, Code> {
        let identity = Self::restore(inception)?;
        inception.check_signature(&identity.root)?;
        Ok(identity)
    }

    /// Like [`Self::from_inception`], for an inception that was verified
    /// before it was stored.
    pub fn restore(inception: &Record) -> Result<Self, Code> {
        let Body::Inception(body) = inception.typed_body() else {
            return Err(Code::BadChain);
        };
        let root = *body.root_pub.as_ed25519().ok_or(Code::UnsupportedVersion)?;
        Ok(Self {
            root,
            slots: BTreeMap::new(),
        })
    }

    /// Verifies a delegation and takes it into the state.
    ///
    /// With [`Code::Disputed`] the delegation is authentic and has been taken
    /// into the state. [`Self::evidence`] then tells whether to store it.
    pub fn apply(&mut self, delegation: &Record, now: u64) -> Result<Applied, Code> {
        let Body::Delegation(body) = delegation.typed_body() else {
            return Err(Code::BadChain);
        };
        delegation.check_signature(&self.root)?;
        if delegation.ts() > now + DELTA_MS || body.generation * 1000 > now + DELTA_MS {
            return Err(Code::FutureTs);
        }
        if now > (body.generation + D_MAX) * 1000 {
            return Err(Code::Expired);
        }
        self.insert(delegation.hash(), body)
    }

    /// Takes in a delegation that was verified before it was stored.
    pub fn restore_delegation(&mut self, delegation: &Record) -> Result<(), Code> {
        let Body::Delegation(body) = delegation.typed_body() else {
            return Err(Code::BadChain);
        };
        match self.insert(delegation.hash(), body) {
            Ok(_) | Err(Code::Disputed) => Ok(()),
            Err(code) => Err(code),
        }
    }

    fn insert(&mut self, hash: RecordHash, body: &DelegationBody) -> Result<Applied, Code> {
        let new = Known {
            hash,
            body: body.clone(),
        };
        let slot_count = self.slots.len();
        let Some(known) = self.slots.get_mut(&body.slot) else {
            if slot_count >= MAX_SLOTS {
                return Err(Code::Policy);
            }
            self.slots.insert(body.slot.clone(), vec![new]);
            return Ok(Applied::Current);
        };
        let current = known[0].body.generation;
        if body.generation < current {
            return Err(Code::Stale);
        }
        if body.generation > current {
            *known = vec![new];
            return Ok(Applied::Current);
        }
        if known.iter().any(|known| known.hash == hash) {
            return Ok(Applied::Duplicate);
        }
        known.push(new);
        known.sort_by_key(|known| known.hash);
        known.truncate(2);
        Err(Code::Disputed)
    }

    /// Steps 7 to 9 for a record other than `id.*`.
    ///
    /// Returns the last millisecond at which the record is valid, provided
    /// that the identity does not change.
    pub fn verify(&self, record: &Record, now: u64) -> Result<u64, Code> {
        let Signer::Slot { slot, generation } = record.signer() else {
            return Err(Code::BadChain);
        };
        let delegation = match self.slots.get(slot).map(Vec::as_slice) {
            None => return Err(Code::BadChain),
            Some([known]) => &known.body,
            Some(_) => return Err(Code::Disputed),
        };
        let window = delegation.not_before * 1000..=delegation.not_after * 1000;
        let is_permitted = *generation == delegation.generation
            && delegation.caps.iter().any(|cap| cap == ANNOUNCE)
            && window.contains(&record.ts());
        let key = match &delegation.key {
            Some(key) if is_permitted => key,
            _ => return Err(Code::BadChain),
        };
        record.check_signature(key.as_ed25519().ok_or(Code::UnsupportedVersion)?)?;
        if record.ts() > now + DELTA_MS {
            return Err(Code::FutureTs);
        }
        let valid_until = (record.expires() - 1).min(*window.end());
        if now > valid_until {
            return Err(Code::Expired);
        }
        Ok(valid_until)
    }

    /// The working key of a slot, for signatures that are not records. The
    /// owner has to have permitted this use.
    pub fn working_key(&self, slot: &str, capability: &str, now: u64) -> Result<&[u8; 32], Code> {
        let delegation = match self.slots.get(slot).map(Vec::as_slice) {
            None => return Err(Code::BadChain),
            Some([known]) => &known.body,
            Some(_) => return Err(Code::Disputed),
        };
        if now + DELTA_MS < delegation.not_before * 1000 {
            return Err(Code::FutureTs);
        }
        if now > delegation.not_after * 1000 {
            return Err(Code::Expired);
        }
        // A delegation without a key withdraws the slot.
        let is_permitted = delegation.caps.iter().any(|cap| cap == capability);
        let key = delegation.key.as_ref().filter(|_| is_permitted);
        key.ok_or(Code::BadChain)?
            .as_ed25519()
            .ok_or(Code::UnsupportedVersion)
    }

    /// The hashes of the delegations kept for a slot. More than one means
    /// that the slot is disputed.
    pub fn evidence(&self, slot: &str) -> impl Iterator<Item = RecordHash> {
        self.slots
            .get(slot)
            .into_iter()
            .flatten()
            .map(|known| known.hash)
    }

    /// The current generation of a slot.
    pub fn generation(&self, slot: &str) -> Option<u64> {
        self.slots.get(slot).map(|known| known[0].body.generation)
    }

    /// Whether a delegation for this slot could be taken in. If not, waiting
    /// for one is pointless.
    pub fn has_room_for(&self, slot: &str) -> bool {
        self.slots.len() < MAX_SLOTS || self.slots.contains_key(slot)
    }

    pub fn is_disputed(&self) -> bool {
        self.slots.values().any(|known| known.len() > 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn identity(caps: &[&str]) -> Identity {
        let root = RootKeys::derive(&Entropy::new([1; 32]), 0);
        let network = Network([1; 8]);
        let key = SigningKey::from_bytes(&[2; 32]);
        let delegation = NewDelegation {
            slot: "node".into(),
            generation: NOW,
            key: Some(PublicKey::ed25519(&key.verifying_key())),
            caps: caps.iter().map(|cap| cap.to_string()).collect(),
            not_before: NOW,
            not_after: NOW + 1000,
        };
        let delegation = root.delegate(network, NOW * 1000, &delegation).unwrap();
        let mut identity = Identity::from_inception(&root.inception(network)).unwrap();
        identity.apply(&delegation, NOW * 1000).unwrap();
        identity
    }

    #[test]
    fn a_working_key_needs_the_capability() {
        let now = NOW * 1000;
        let permitted = identity(&[ANNOUNCE, ENDPOINT]);
        assert!(permitted.working_key("node", ENDPOINT, now).is_ok());
        let limited = identity(&[ANNOUNCE]);
        assert_eq!(
            limited.working_key("node", ENDPOINT, now),
            Err(Code::BadChain)
        );
    }
}
