//! Proves to the other side which Hub it is connected to.

use std::fmt;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use crustline_core::Code;
use crustline_core::cbor::{self, Value};
use crustline_core::hello::Hello;
use crustline_core::identity::ENDPOINT;
use crustline_core::record::{Network, Record, RecordType, SubjectId};
use crustline_core::verifier::Verifier;
use ed25519_dalek::SigningKey;

use crate::identity::{LocalIdentity, SLOT};
use crate::tls::{Channel, Connection};
use crate::{random, system_clock};

const PATH: &str = "/crustline/v1/hello";
const MAX_REQUEST: usize = 64;
const MAX_ANSWER: usize = 4096;

struct Prover {
    network: Network,
    id: SubjectId,
    key: SigningKey,
    records: Vec<Vec<u8>>,
    channel: Channel,
}

/// Answers requests for a proof. `channel` is that of the certificate with
/// which the answers are served.
pub fn router(identity: &LocalIdentity, channel: Channel) -> Router {
    let prover = Prover {
        network: identity.network(),
        id: identity.id(),
        key: identity.key().clone(),
        records: identity.records().map(|record| record.wire().into()).into(),
        channel,
    };
    Router::new()
        .route(PATH, post(prove))
        .layer(DefaultBodyLimit::max(MAX_REQUEST))
        .with_state(Arc::new(prover))
}

async fn prove(State(prover): State<Arc<Prover>>, body: Bytes) -> Response {
    let nonce = match cbor::decode(&body) {
        Ok(Value::Array(fields)) => match &fields[..] {
            [Value::Bytes(nonce)] => nonce.as_slice().try_into().ok(),
            _ => None,
        },
        _ => None,
    };
    let Some(nonce) = nonce else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let hello = Hello {
        network: prover.network,
        hub: prover.id,
        nonce,
        channel: prover.channel,
    };
    let records = prover.records.iter().cloned().map(Value::Bytes).collect();
    let answer = Value::Map(vec![
        (Value::Uint(0), Value::Array(records)),
        (Value::Uint(1), Value::Bytes(hello.sign(&prover.key).into())),
    ]);
    let kind = [(header::CONTENT_TYPE, "application/cbor")];
    (kind, cbor::encode(&answer)).into_response()
}

/// The program at the other end could not prove that it is the right one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Impostor {
    /// Its identity records are refused.
    Identity(Code),
    /// It is somebody else.
    Other(SubjectId),
    /// The proof does not fit its key or this connection.
    Proof,
}

impl fmt::Display for Impostor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Identity(code) => write!(f, "its identity is refused: {code}"),
            Self::Other(id) => write!(f, "another identity answered: {}", hex::encode(id.0)),
            Self::Proof => f.write_str("it cannot prove that this connection is its own"),
        }
    }
}

impl std::error::Error for Impostor {}

/// Asks for a proof and returns who gave it. Without an `expected` identity,
/// anybody in the network is accepted.
pub async fn verify(
    connection: &mut Connection,
    network: Network,
    expected: Option<SubjectId>,
) -> Result<SubjectId> {
    let nonce = random()?;
    let answer = connection
        .post(PATH, vec![Value::Bytes(nonce.into())], MAX_ANSWER)
        .await?;
    let (records, signature) = read(answer).context("the proof is malformed")?;
    let (id, key) = current_key(network, &records, system_clock()).map_err(Impostor::Identity)?;
    if expected.is_some_and(|expected| expected != id) {
        bail!(Impostor::Other(id));
    }
    let hello = Hello {
        network,
        hub: id,
        nonce,
        channel: connection.channel(),
    };
    if !hello.is_signed_by(&key, &signature) {
        bail!(Impostor::Proof);
    }
    Ok(id)
}

fn read(answer: Value) -> Option<(Vec<Vec<u8>>, [u8; 64])> {
    let Value::Map(fields) = answer else {
        return None;
    };
    // Later versions may add fields.
    let mut fields = fields.into_iter();
    match (fields.next()?, fields.next()?) {
        ((Value::Uint(0), Value::Array(records)), (Value::Uint(1), Value::Bytes(signature))) => {
            let records = records.into_iter().map(|record| match record {
                Value::Bytes(wire) => Some(wire),
                _ => None,
            });
            Some((records.collect::<Option<_>>()?, signature.try_into().ok()?))
        }
        _ => None,
    }
}

/// Verifies the records of one identity and returns its working key.
pub fn current_key(
    network: Network,
    records: &[Vec<u8>],
    now: u64,
) -> Result<(SubjectId, [u8; 32]), Code> {
    let first = Record::parse(records.first().ok_or(Code::BadChain)?)?;
    if first.record_type() != RecordType::Inception {
        return Err(Code::BadChain);
    }
    let id = first.subject_id();
    let mut verifier = Verifier::new(network);
    for wire in records {
        verifier.process(wire, now)?;
    }
    let identity = verifier.identity(id).ok_or(Code::BadChain)?;
    Ok((id, *identity.working_key(SLOT, ENDPOINT, now)?))
}
