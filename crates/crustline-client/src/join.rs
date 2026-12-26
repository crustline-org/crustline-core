//! Signs a player in to a server, directly and without any Hub.

use std::fmt;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use crustline_core::Code;
use crustline_core::announcement::{Endpoint, Purpose, Transport};
use crustline_core::cbor::Value;
use crustline_core::compat::Descriptor;
use crustline_core::identity::ENDPOINT;
use crustline_core::join::{Attempt, Place, player_key};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};
use crustline_core::verifier::Verifier;
use crustline_net::hub::HubAddress;
use crustline_net::identity::SLOT;
use crustline_net::outgoing::{AddressRange, resolve};
use crustline_net::random;
use crustline_net::tls::{Connection, Refused};
use tokio::net::ToSocketAddrs;

/// For a complete attempt with one address.
const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ANSWER: usize = 64 * 1024;
/// For the list of Hubs, without which the player is signed in as well.
const HUBS_TIMEOUT: Duration = Duration::from_secs(2);
/// Most Hubs that are taken from one server.
const MAX_HUBS: usize = 16;

/// The server to sign in to, and what is already known about it.
pub struct Target<'a> {
    pub network: Network,
    pub server: SubjectId,
    /// Identity records from Hubs or from an earlier visit. They reveal a
    /// server that shows an outdated key.
    pub identity: &'a [Vec<u8>],
}

#[derive(Debug, PartialEq, Eq)]
pub struct Joined {
    /// The key by which this server knows the player.
    pub player: [u8; 32],
    pub is_new: bool,
    /// Lets the player into the game. An older node gives none.
    pub token: Option<Token>,
    /// What the server needs from the game of the player.
    pub compat: Descriptor,
    /// Everybody in the test room.
    pub present: Vec<[u8; 32]>,
    /// The identity records that the server showed.
    pub identity: Vec<Vec<u8>>,
    /// Hubs that the server says it uses. Empty if it does not tell.
    pub hubs: Vec<HubAddress>,
}

/// Whoever has it is taken for the player, so it goes only to the game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub text: String,
    /// Unix milliseconds.
    pub expires: u64,
}

/// Tries the addresses of a server in the order it prefers. The server chose
/// them, so apart from public ones only those in `allowed` are contacted.
/// The nickname is for the game. The server refuses one that is not 1 to 24
/// printable ASCII characters.
pub async fn join(
    target: &Target<'_>,
    endpoints: &[Endpoint],
    allowed: &[AddressRange],
    secret: &Entropy,
    now: u64,
    nickname: Option<&str>,
) -> Result<Joined> {
    let mut endpoints: Vec<_> = endpoints
        .iter()
        .filter(|endpoint| {
            endpoint.purpose == Purpose::Node && endpoint.transport == Transport::Tcp
        })
        .collect();
    endpoints.sort_by_key(|endpoint| endpoint.priority);
    let mut last = None;
    for Endpoint { host, port, .. } in endpoints {
        let attempt = join_at(target, (host, *port), allowed, secret, now, nickname);
        match tokio::time::timeout(TIMEOUT, attempt).await {
            Ok(Ok(joined)) => return Ok(joined),
            // It is the right server, so its other addresses say the same.
            Ok(Err(error)) if error.is::<Refusal>() => return Err(error),
            Ok(Err(error)) => last = Some(error),
            Err(_) => last = Some(anyhow::anyhow!("the server does not answer")),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("the server has no address for sign-in")))
}

async fn join_at(
    target: &Target<'_>,
    (host, port): (&str, u16),
    allowed: &[AddressRange],
    secret: &Entropy,
    now: u64,
    nickname: Option<&str>,
) -> Result<Joined> {
    let addresses = resolve(host, port, allowed).await?;
    let mut connection = NodeConnection::open(addresses.as_slice()).await?;
    let started = connection.begin(target, now).await?;
    let key = player_key(secret, target.server);
    let player = key.verifying_key().to_bytes();
    let signature = started.attempt.sign_as_player(&key);
    let accepted = connection
        .finish(&started.attempt.server_nonce, &player, &signature, nickname)
        .await
        .map_err(|error| match error.downcast::<Refused>() {
            Ok(Refused(reason)) => Refusal(reason).into(),
            Err(error) => error,
        })?;
    let hubs = tokio::time::timeout(HUBS_TIMEOUT, connection.hubs()).await;
    Ok(Joined {
        player,
        is_new: accepted.is_new,
        token: accepted.token,
        compat: started.compat,
        present: accepted.present,
        identity: started.identity,
        hubs: hubs.ok().and_then(Result::ok).unwrap_or_default(),
    })
}

/// A connection to a node. Who is at the other end is known only after
/// [`Self::begin`].
pub struct NodeConnection(Connection);

/// The server has proven that this connection ends at it.
pub struct Started {
    pub attempt: Attempt,
    pub identity: Vec<Vec<u8>>,
    pub compat: Descriptor,
}

/// The answer of the server to a player who has signed in.
#[derive(Debug, PartialEq, Eq)]
pub struct Accepted {
    pub is_new: bool,
    /// Who is in the test room.
    pub present: Vec<[u8; 32]>,
    pub token: Option<Token>,
}

/// The server at this address could not prove that it is the right one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Impostor {
    /// Its identity records are refused or belong to another server.
    Identity(Code),
    /// The proof does not fit its key or this connection.
    Proof,
}

impl fmt::Display for Impostor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Identity(code) => write!(f, "this is not the expected server: {code}"),
            Self::Proof => f.write_str("the server cannot prove that this connection is its own"),
        }
    }
}

impl std::error::Error for Impostor {}

/// The server has proven who it is and does not let the player in, for example
/// because of a ban. The text is from the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal(pub String);

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the server refused: {}", self.0)
    }
}

impl std::error::Error for Refusal {}

impl NodeConnection {
    pub async fn open(address: impl ToSocketAddrs) -> Result<Self> {
        Ok(Self(Connection::open(address).await?))
    }

    /// Verifies that the connection ends at the expected server.
    pub async fn begin(&mut self, target: &Target<'_>, now: u64) -> Result<Started> {
        let client_nonce = random()?;
        let answer = self
            .post("begin", vec![Value::Bytes(client_nonce.into())])
            .await?;
        let compat = match fields(answer.clone()) {
            Ok([_, _, _, _, compat]) => Descriptor::from_value(&compat),
            _ => Descriptor::default(),
        };
        let [server_nonce, expires, identity, signature] = fields(answer)?;
        let (Value::Uint(expires), Value::Array(identity)) = (expires, identity) else {
            bail!(MALFORMED);
        };
        let identity = identity.into_iter().map(|record| match record {
            Value::Bytes(wire) => Ok(wire),
            _ => bail!(MALFORMED),
        });
        let identity = identity.collect::<Result<Vec<_>>>()?;
        let attempt = Attempt {
            place: Place::Node,
            network: target.network,
            server: target.server,
            client_nonce,
            server_nonce: sized(server_nonce)?,
            channel: self.0.channel(),
            expires,
        };
        let key = server_key(target, &identity, now).map_err(Impostor::Identity)?;
        if !attempt.is_signed_by_node(&key, &sized(signature)?) {
            bail!(Impostor::Proof);
        }
        Ok(Started {
            attempt,
            identity,
            compat,
        })
    }

    pub async fn finish(
        &mut self,
        server_nonce: &[u8; 32],
        player: &[u8; 32],
        signature: &[u8; 64],
        nickname: Option<&str>,
    ) -> Result<Accepted> {
        let bytes = [server_nonce.as_slice(), player, signature];
        let mut items: Vec<_> = bytes.map(|bytes| Value::Bytes(bytes.to_vec())).into();
        items.extend(nickname.map(Value::text));
        let answer = self.post("finish", items).await?;
        let token = match fields(answer.clone()) {
            Ok([_, _, Value::Text(text), Value::Uint(expires)]) => Some(Token { text, expires }),
            _ => None,
        };
        let [Value::Bool(is_new), Value::Array(present)] = fields(answer)? else {
            bail!(MALFORMED);
        };
        let present = present.into_iter().map(sized).collect::<Result<_>>()?;
        Ok(Accepted {
            is_new,
            present,
            token,
        })
    }

    /// Hubs that the server says it uses.
    pub async fn hubs(&mut self) -> Result<Vec<HubAddress>> {
        let Value::Array(hubs) = self.0.get("/crustline/v1/hubs", MAX_ANSWER).await? else {
            bail!(MALFORMED);
        };
        let hubs = hubs.into_iter().filter_map(|hub| match hub {
            Value::Text(address) => address.parse().ok(),
            _ => None,
        });
        Ok(hubs.take(MAX_HUBS).collect())
    }

    async fn post(&mut self, step: &str, items: Vec<Value>) -> Result<Value> {
        let path = format!("/crustline/v1/join/{step}");
        self.0.post(&path, items, MAX_ANSWER).await
    }
}

/// Checks that a game is connected to the expected server, which has signed
/// `attempt` for this connection.
pub fn verify_game_server(
    target: &Target<'_>,
    attempt: &Attempt,
    shown: &[Vec<u8>],
    signature: &[u8; 64],
    now: u64,
) -> Result<(), Impostor> {
    let key = server_key(target, shown, now).map_err(Impostor::Identity)?;
    if attempt.is_signed_by_node(&key, signature) {
        Ok(())
    } else {
        Err(Impostor::Proof)
    }
}

/// Finds the current working key of the server. A dispute or a newer key
/// among the records known before makes the server's own records invalid.
fn server_key(target: &Target<'_>, shown: &[Vec<u8>], now: u64) -> Result<[u8; 32], Code> {
    let mut verifier = Verifier::new(target.network);
    for wire in target.identity {
        // Records known before may have expired since.
        let _ = verifier.process(wire, now);
    }
    for wire in shown {
        verifier.process(wire, now)?;
    }
    let identity = verifier.identity(target.server).ok_or(Code::BadChain)?;
    identity.working_key(SLOT, ENDPOINT, now).copied()
}

const MALFORMED: &str = "the answer of the server is malformed";

fn fields<const N: usize>(value: Value) -> Result<[Value; N]> {
    let Value::Map(entries) = value else {
        bail!(MALFORMED);
    };
    let values: Vec<_> = (0..)
        .zip(entries)
        .filter(|(expected, (key, _))| *key == Value::Uint(*expected))
        .map(|(_, (_, value))| value)
        .take(N)
        .collect();
    values.try_into().ok().context(MALFORMED)
}

fn sized<const N: usize>(value: Value) -> Result<[u8; N]> {
    match value {
        Value::Bytes(bytes) => bytes.try_into().ok().context(MALFORMED),
        _ => bail!(MALFORMED),
    }
}
