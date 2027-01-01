//! The messages between the programs of a player and the service: one CBOR
//! array for a request, and one for its answer.

use anyhow::{Result, bail, ensure};
use crustline_core::cbor::{self, Value};
use crustline_core::join::{Attempt, Place};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};
use zeroize::Zeroizing;

use super::Question;

const VERSION: u64 = 1;
/// A server shows its records in an answer of at most 64 KiB, and as many can
/// be known from before.
pub const MAX_BYTES: usize = 160 * 1024;
pub const MALFORMED: &str = "the answer of the keeper is malformed";

/// What a program wants. An optional text names the person whose player it is.
pub enum Request {
    Create,
    Key(SubjectId),
    Sign(Box<Question>),
    Words(Option<String>),
    Restore(Option<String>, Entropy),
    Forget(Option<String>),
    Look(Option<String>),
    Offer(Entropy),
    Accept(Option<String>),
}

impl Request {
    pub fn encode(&self, network: Network) -> Zeroizing<Vec<u8>> {
        let person = |name: &Option<String>| name.as_ref().map_or(Value::Null, Value::text);
        let (kind, fields) = match self {
            Self::Create => (0, vec![]),
            Self::Key(server) => (1, vec![bytes(&server.0)]),
            Self::Sign(question) => (2, encode_question(question)),
            Self::Words(name) => (3, vec![person(name)]),
            Self::Restore(name, secret) => (4, vec![person(name), bytes(secret.as_bytes())]),
            Self::Forget(name) => (5, vec![person(name)]),
            Self::Look(name) => (6, vec![person(name)]),
            Self::Offer(secret) => (7, vec![bytes(secret.as_bytes())]),
            Self::Accept(name) => (8, vec![person(name)]),
        };
        let mut items = vec![Value::Uint(VERSION), Value::Uint(kind), bytes(&network.0)];
        items.extend(fields);
        Zeroizing::new(cbor::encode(&Value::Array(items)))
    }

    pub fn decode(request: &[u8]) -> Result<(Network, Self)> {
        let malformed = "the request is malformed";
        let Ok(Value::Array(items)) = cbor::decode(request) else {
            bail!(malformed);
        };
        let mut items = items.into_iter();
        let Some(Value::Uint(version)) = items.next() else {
            bail!(malformed);
        };
        ensure!(
            version == VERSION,
            "the request is of version {version}, and this keeper knows only version {VERSION}"
        );
        let mut items = Items(items);
        let (kind, network) = (items.uint()?, Network(items.sized()?));
        let request = match kind {
            0 => Self::Create,
            1 => Self::Key(SubjectId(items.sized()?)),
            2 => Self::Sign(Box::new(decode_question(network, &mut items)?)),
            3 => Self::Words(items.person()?),
            4 => Self::Restore(items.person()?, Entropy::new(items.sized()?)),
            5 => Self::Forget(items.person()?),
            6 => Self::Look(items.person()?),
            7 => Self::Offer(Entropy::new(items.sized()?)),
            8 => Self::Accept(items.person()?),
            _ => bail!("this keeper does not know the request"),
        };
        ensure!(items.0.next().is_none(), malformed);
        Ok((network, request))
    }
}

fn encode_question(question: &Question) -> Vec<Value> {
    let attempt = &question.attempt;
    let records =
        |records: &[Vec<u8>]| Value::Array(records.iter().map(|wire| bytes(wire)).collect());
    vec![
        Value::Bool(attempt.place == Place::Game),
        bytes(&attempt.server.0),
        bytes(&attempt.client_nonce),
        bytes(&attempt.server_nonce),
        bytes(&attempt.channel),
        Value::Uint(attempt.expires),
        bytes(&question.proof),
        records(&question.known),
        records(&question.shown),
    ]
}

fn decode_question(network: Network, items: &mut Items) -> Result<Question> {
    let place = match items.0.next() {
        Some(Value::Bool(false)) => Place::Node,
        Some(Value::Bool(true)) => Place::Game,
        _ => bail!("the request is malformed"),
    };
    Ok(Question {
        attempt: Attempt {
            place,
            network,
            server: SubjectId(items.sized()?),
            client_nonce: items.sized()?,
            server_nonce: items.sized()?,
            channel: items.sized()?,
            expires: items.uint()?,
        },
        proof: items.sized()?,
        known: items.records()?,
        shown: items.records()?,
    })
}

struct Items(std::vec::IntoIter<Value>);

impl Items {
    fn uint(&mut self) -> Result<u64> {
        match self.0.next() {
            Some(Value::Uint(number)) => Ok(number),
            _ => bail!("the request is malformed"),
        }
    }

    fn sized<const N: usize>(&mut self) -> Result<[u8; N]> {
        if let Some(Value::Bytes(bytes)) = self.0.next()
            && let Ok(bytes) = Zeroizing::new(bytes).as_slice().try_into()
        {
            return Ok(bytes);
        }
        bail!("the request is malformed")
    }

    fn person(&mut self) -> Result<Option<String>> {
        match self.0.next() {
            Some(Value::Null) => Ok(None),
            Some(Value::Text(name)) => Ok(Some(name)),
            _ => bail!("the request is malformed"),
        }
    }

    fn records(&mut self) -> Result<Vec<Vec<u8>>> {
        let Some(Value::Array(records)) = self.0.next() else {
            bail!("the request is malformed");
        };
        let records = records.into_iter().map(|record| match record {
            Value::Bytes(wire) => Ok(wire),
            _ => bail!("the request is malformed"),
        });
        records.collect()
    }
}

/// The answer to a request that was done.
pub fn done(content: &[u8]) -> Zeroizing<Vec<u8>> {
    answer(0, bytes(content))
}

/// The answer to a request that was not done.
pub fn refusal(error: &anyhow::Error) -> Zeroizing<Vec<u8>> {
    answer(1, Value::text(format!("{error:#}")))
}

fn answer(kind: u64, content: Value) -> Zeroizing<Vec<u8>> {
    let answer = Value::Array(vec![Value::Uint(kind), content]);
    Zeroizing::new(cbor::encode(&answer))
}

/// What an answer brings, or the error in it.
pub fn content(answer: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let Ok(Value::Array(items)) = cbor::decode(answer) else {
        bail!(MALFORMED);
    };
    match <[Value; 2]>::try_from(items) {
        Ok([Value::Uint(0), Value::Bytes(content)]) => Ok(Zeroizing::new(content)),
        Ok([Value::Uint(1), Value::Text(error)]) => bail!("the keeper refused: {error}"),
        _ => bail!(MALFORMED),
    }
}

fn bytes(bytes: &[u8]) -> Value {
    Value::Bytes(bytes.to_vec())
}
