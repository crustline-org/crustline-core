//! The record envelope of CRUST-1, sections 3, 6 and 7.

use ed25519_dalek::{Signer as _, SigningKey};
use sha2::{Digest, Sha256};

use crate::Code;
use crate::cbor::{self, Value};
use crate::identity::{DelegationBody, InceptionBody};
use crate::signature;

const RECORD_LABEL: &[u8] = b"crustline/v1/record\0";
const ID_LABEL: &[u8] = b"crustline/v1/id\0";

/// No record of any type may be larger than this on the wire, in bytes.
pub const MAX_WIRE_SIZE: usize = 8192;
pub(crate) const MAX_IDENTITY_SIZE: usize = 512;

const MAX_MILLIS: u64 = (1 << 53) - 1;
pub(crate) const MAX_SECONDS: u64 = MAX_MILLIS / 1000;
const MINUTE: u64 = 60_000;
const DAY: u64 = 24 * 60 * MINUTE;

pub(crate) const INCEPTION: &str = "id.inception";
pub(crate) const DELEGATION: &str = "id.delegation";

/// Identifies a network. Records of other networks are refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Network(pub [u8; 8]);

/// A ServerID or a HubID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SubjectId(pub [u8; 32]);

/// SHA-256 of a payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RecordHash(pub [u8; 32]);

/// Which key signed a record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signer {
    Root,
    Slot { slot: String, generation: u64 },
}

/// The groups of types that are verified differently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordType {
    Inception,
    Delegation,
    /// Any record signed by a delegated key, including unknown types.
    Other,
}

/// The longest lifetime of a record type, in milliseconds.
///
/// Only meaningful for types other than `id.*`.
pub fn max_lifetime(kind: &str) -> u64 {
    limits(kind).lifetime
}

struct Limits {
    size: usize,
    lifetime: u64,
    /// Whether the type has its own row in the specification.
    registered: bool,
}

fn limits(kind: &str) -> Limits {
    let (size, lifetime) = match kind {
        "server.profile" => (MAX_WIRE_SIZE, 30 * DAY),
        "server.announce" => (2048, 15 * MINUTE),
        "hub.announce" | "relay.announce" => (2048, DAY),
        "list.head" | "list.entry" => (2048, 365 * DAY),
        "advisory" => (4096, 365 * DAY),
        _ if kind.starts_with("attest.") => (2048, 365 * DAY),
        _ => {
            return Limits {
                size: MAX_WIRE_SIZE,
                lifetime: 365 * DAY,
                registered: false,
            };
        }
    };
    Limits {
        size,
        lifetime,
        registered: true,
    }
}

/// The contents of a record that is about to be signed.
#[derive(Clone, Debug)]
pub struct Draft {
    pub network: Network,
    pub kind: String,
    pub subject: SubjectId,
    pub tag: Vec<u8>,
    pub ts: u64,
    pub expires: u64,
    pub deleted: bool,
    pub signer: Signer,
    pub must: Vec<String>,
    pub body: Value,
}

impl Draft {
    /// Signs the record. Fails if the contents break a rule of the format.
    pub fn sign(self, key: &SigningKey) -> Result<Record, Code> {
        let signer = match self.signer {
            Signer::Root => vec![Value::Uint(0)],
            Signer::Slot { slot, generation } => {
                vec![Value::Uint(1), Value::Text(slot), Value::Uint(generation)]
            }
        };
        let payload = cbor::encode(&Value::fields([
            (0, Value::Uint(1)),
            (1, Value::Bytes(self.network.0.into())),
            (2, Value::Text(self.kind)),
            (3, Value::Bytes(self.subject.0.into())),
            (4, Value::Bytes(self.tag)),
            (5, Value::Uint(self.ts)),
            (6, Value::Uint(self.expires)),
            (7, Value::Bool(self.deleted)),
            (8, Value::Array(signer)),
            (
                9,
                Value::Array(self.must.into_iter().map(Value::Text).collect()),
            ),
            (10, self.body),
        ]));
        let sig = key.sign(&signed_message(&payload)).to_bytes();
        let wire = Value::Array(vec![Value::Bytes(payload), Value::Bytes(sig.into())]);
        Record::parse(&cbor::encode(&wire))
    }
}

#[derive(Clone)]
pub(crate) enum Body {
    Inception(InceptionBody),
    Delegation(DelegationBody),
    Other(Value),
}

/// A record whose format has been checked, but not its signature.
#[derive(Clone)]
pub struct Record {
    wire: Vec<u8>,
    payload: Vec<u8>,
    signature: [u8; 64],
    network: Network,
    kind: String,
    subject: SubjectId,
    tag: Vec<u8>,
    ts: u64,
    expires: u64,
    deleted: bool,
    signer: Signer,
    must: Vec<String>,
    body: Body,
}

impl Record {
    /// Steps 1 to 5 of the verification procedure.
    pub fn parse(wire: &[u8]) -> Result<Self, Code> {
        if wire.len() > MAX_WIRE_SIZE {
            return Err(Code::TooLarge);
        }
        let (payload, signature) = open_wire(wire).ok_or(Code::BadFormat)?;
        let Ok(Value::Map(fields)) = cbor::decode(&payload) else {
            return Err(Code::BadFormat);
        };
        match fields.first() {
            Some((Value::Uint(0), Value::Uint(1))) => {}
            Some((Value::Uint(0), Value::Uint(_))) => return Err(Code::UnsupportedVersion),
            _ => return Err(Code::BadFormat),
        }
        let envelope = Envelope::read(fields).ok_or(Code::BadFormat)?;
        if envelope.kind.starts_with("id.") && ![INCEPTION, DELEGATION].contains(&&*envelope.kind) {
            return Err(Code::UnsupportedVersion);
        }
        let subject = match &*envelope.kind {
            INCEPTION => SubjectId(sha256(&[ID_LABEL, &payload])),
            _ => SubjectId(envelope.subject),
        };
        let size = match &*envelope.kind {
            INCEPTION | DELEGATION => MAX_IDENTITY_SIZE,
            kind => limits(kind).size,
        };
        if wire.len() > size {
            return Err(Code::TooLarge);
        }
        let body = envelope.check_type_rules().ok_or(Code::BadFormat)?;
        Ok(Self {
            wire: wire.to_vec(),
            payload,
            signature,
            network: envelope.network,
            kind: envelope.kind,
            subject,
            tag: envelope.tag,
            ts: envelope.ts,
            expires: envelope.expires,
            deleted: envelope.deleted,
            signer: envelope.signer,
            must: envelope.must,
            body,
        })
    }

    /// Step 6 of the verification procedure.
    pub fn check_network(&self, network: Network) -> Result<(), Code> {
        if self.network == network {
            Ok(())
        } else {
            Err(Code::WrongNetwork)
        }
    }

    pub(crate) fn check_signature(&self, key: &[u8; 32]) -> Result<(), Code> {
        if signature::verify(key, &signed_message(&self.payload), &self.signature) {
            Ok(())
        } else {
            Err(Code::BadSignature)
        }
    }

    /// The original bytes. Store and forward these, never a new encoding.
    pub fn wire(&self) -> &[u8] {
        &self.wire
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    pub fn hash(&self) -> RecordHash {
        RecordHash(sha256(&[&self.payload]))
    }

    pub fn network(&self) -> Network {
        self.network
    }

    /// The `type` field.
    pub fn kind(&self) -> &str {
        &self.kind
    }

    pub fn record_type(&self) -> RecordType {
        match self.body {
            Body::Inception(_) => RecordType::Inception,
            Body::Delegation(_) => RecordType::Delegation,
            Body::Other(_) => RecordType::Other,
        }
    }

    /// The identity this record belongs to. For an inception, this is the
    /// identifier computed from the payload.
    pub fn subject_id(&self) -> SubjectId {
        self.subject
    }

    pub fn tag(&self) -> &[u8] {
        &self.tag
    }

    pub fn ts(&self) -> u64 {
        self.ts
    }

    pub fn expires(&self) -> u64 {
        self.expires
    }

    /// Whether this record withdraws earlier versions.
    pub fn is_deletion(&self) -> bool {
        self.deleted
    }

    pub fn signer(&self) -> &Signer {
        &self.signer
    }

    /// Capabilities a program needs before it may interpret the body.
    pub fn must(&self) -> &[String] {
        &self.must
    }

    /// The body of a record other than `id.*`.
    pub fn body(&self) -> Option<&Value> {
        match &self.body {
            Body::Other(value) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn typed_body(&self) -> &Body {
        &self.body
    }
}

fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize().into()
}

fn signed_message(payload: &[u8]) -> Vec<u8> {
    [RECORD_LABEL, &sha256(&[payload])].concat()
}

fn open_wire(wire: &[u8]) -> Option<(Vec<u8>, [u8; 64])> {
    let Value::Array(parts) = cbor::decode(wire).ok()? else {
        return None;
    };
    let [Value::Bytes(payload), Value::Bytes(sig)] = <[Value; 2]>::try_from(parts).ok()? else {
        return None;
    };
    Some((payload, sig.try_into().ok()?))
}

/// The common fields, before the rules of the type are applied.
struct Envelope {
    network: Network,
    kind: String,
    subject: [u8; 32],
    tag: Vec<u8>,
    ts: u64,
    expires: u64,
    deleted: bool,
    signer: Signer,
    must: Vec<String>,
    body: Vec<(Value, Value)>,
    has_unknown_fields: bool,
}

impl Envelope {
    fn read(fields: Vec<(Value, Value)>) -> Option<Self> {
        let mut fields = FieldReader::new(fields);
        fields.next(0)?;
        Some(Self {
            network: Network(fields.bytes(1)?.try_into().ok()?),
            kind: Some(fields.text(2)?).filter(|kind| is_type(kind))?,
            subject: fields.bytes(3)?.try_into().ok()?,
            tag: Some(fields.bytes(4)?).filter(|tag| tag.len() <= 64)?,
            ts: fields.uint(5, MAX_MILLIS)?,
            expires: fields.uint(6, MAX_MILLIS)?,
            deleted: match fields.next(7)? {
                Value::Bool(deleted) => deleted,
                _ => return None,
            },
            signer: read_signer(fields.next(8)?)?,
            must: fields.names(9, 16)?,
            body: match fields.next(10)? {
                Value::Map(body) => body,
                _ => return None,
            },
            has_unknown_fields: !fields.is_empty(),
        })
    }

    /// Step 5(c). Returns `None` if a rule of the type is broken.
    fn check_type_rules(&self) -> Option<Body> {
        let is_plain = !self.deleted && self.signer == Signer::Root && self.must.is_empty();
        let body = self.body.clone();
        match &*self.kind {
            INCEPTION => {
                let is_fixed = self.subject == [0; 32]
                    && self.tag.is_empty()
                    && self.ts == 0
                    && self.expires == 0
                    && !self.has_unknown_fields;
                (is_plain && is_fixed).then_some(())?;
                InceptionBody::read(body).map(Body::Inception)
            }
            DELEGATION => {
                let slot = String::from_utf8(self.tag.clone()).ok()?;
                (is_plain && is_slot(&slot)).then_some(())?;
                let body = DelegationBody::read(slot, body)?;
                (self.expires == body.not_after * 1000).then_some(Body::Delegation(body))
            }
            kind => {
                let limits = limits(kind);
                let lifetime = self.expires.checked_sub(self.ts)?;
                let is_valid = self.signer != Signer::Root
                    && (1..=limits.lifetime).contains(&lifetime)
                    && (!self.deleted
                        || (body.is_empty()
                            && (!limits.registered || lifetime == limits.lifetime)));
                is_valid.then_some(Body::Other(Value::Map(body)))
            }
        }
    }
}

fn read_signer(value: Value) -> Option<Signer> {
    let Value::Array(parts) = value else {
        return None;
    };
    match &parts[..] {
        [Value::Uint(0)] => Some(Signer::Root),
        [Value::Uint(1), Value::Text(slot), Value::Uint(generation)]
            if is_slot(slot) && *generation <= MAX_SECONDS =>
        {
            Some(Signer::Slot {
                slot: slot.clone(),
                generation: *generation,
            })
        }
        _ => None,
    }
}

fn is_name_byte(byte: u8) -> bool {
    matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-')
}

fn is_slot(slot: &str) -> bool {
    (1..=32).contains(&slot.len()) && slot.bytes().all(is_name_byte)
}

fn is_type(kind: &str) -> bool {
    kind.len() <= 64
        && kind.starts_with(|first: char| first.is_ascii_lowercase())
        && kind
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(is_name_byte))
}

/// Reads the fields of a map with integer keys in ascending order.
pub(crate) struct FieldReader(std::iter::Peekable<std::vec::IntoIter<(Value, Value)>>);

impl FieldReader {
    pub(crate) fn new(fields: Vec<(Value, Value)>) -> Self {
        Self(fields.into_iter().peekable())
    }

    /// Takes the next field if it has this key.
    pub(crate) fn next(&mut self, key: u64) -> Option<Value> {
        self.0
            .next_if(|(found, _)| *found == Value::Uint(key))
            .map(|(_, value)| value)
    }

    pub(crate) fn is_empty(&mut self) -> bool {
        self.0.peek().is_none()
    }

    pub(crate) fn uint(&mut self, key: u64, max: u64) -> Option<u64> {
        match self.next(key)? {
            Value::Uint(number) if number <= max => Some(number),
            _ => None,
        }
    }

    pub(crate) fn bytes(&mut self, key: u64) -> Option<Vec<u8>> {
        match self.next(key)? {
            Value::Bytes(bytes) => Some(bytes),
            _ => None,
        }
    }

    fn text(&mut self, key: u64) -> Option<String> {
        match self.next(key)? {
            Value::Text(text) => Some(text),
            _ => None,
        }
    }

    /// A list of distinct names of 1 to 64 bytes.
    pub(crate) fn names(&mut self, key: u64, max: usize) -> Option<Vec<String>> {
        let Value::Array(items) = self.next(key)? else {
            return None;
        };
        if items.len() > max {
            return None;
        }
        let mut names = Vec::with_capacity(items.len());
        for item in items {
            match item {
                Value::Text(name) if (1..=64).contains(&name.len()) && !names.contains(&name) => {
                    names.push(name);
                }
                _ => return None,
            }
        }
        Some(names)
    }
}
