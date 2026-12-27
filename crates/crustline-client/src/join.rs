//! Signs a player in to a server, directly and without any Hub.

use std::fmt;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use crustline_chip::keeper::{Player, Question};
use crustline_core::Code;
use crustline_core::announcement::{Endpoint, Purpose, Transport};
use crustline_core::cbor::Value;
use crustline_core::compat::Descriptor;
use crustline_core::join::{Attempt, GameCertificate, Place, server_key};
use crustline_core::record::{Network, SubjectId};
use crustline_net::door::Pass;
use crustline_net::hub::HubAddress;
use crustline_net::outgoing::{AddressRange, resolve};
use crustline_net::random;
use crustline_net::tls::{Connection, Refused, Unready};
use tokio::net::ToSocketAddrs;

use crate::device::{Chip, DeviceRequired, key_name};
use crate::door::Door;

/// For a complete attempt with one address.
const TIMEOUT: Duration = Duration::from_secs(10);
/// For an attempt in which the computer may have to enroll first. A chip can
/// take half a minute to make its keys.
const ENROLLMENT_TIMEOUT: Duration = Duration::from_secs(150);
const MAX_ANSWER: usize = 64 * 1024;
/// For each question after the sign-in, which is valid without an answer.
const EXTRA_TIMEOUT: Duration = Duration::from_secs(2);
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
    /// By what the game recognizes the game server. Not every game needs it.
    pub game_certificate: Option<GameCertificate>,
    /// Set if the game is entered through the node.
    pub door: Option<Door>,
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
    player: &dyn Player,
    now: u64,
    nickname: Option<&str>,
) -> Result<Joined> {
    join_from(target, endpoints, allowed, player, now, nickname, None).await
}

/// As [`join`], from a computer with a chip. On a server that checks devices
/// the computer enrolls if it has not yet, which can take a while, and the
/// chip signs the sign-in. Without a chip, such a server ends the attempt
/// with [`DeviceRequired`]. Other servers do not learn about the chip.
pub async fn join_from(
    target: &Target<'_>,
    endpoints: &[Endpoint],
    allowed: &[AddressRange],
    player: &dyn Player,
    now: u64,
    nickname: Option<&str>,
    chip: Option<&dyn Chip>,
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
        let attempt = join_at(target, (host, *port), allowed, player, now, nickname, chip);
        let limit = if chip.is_some() {
            ENROLLMENT_TIMEOUT
        } else {
            TIMEOUT
        };
        match tokio::time::timeout(limit, attempt).await {
            Ok(Ok(joined)) => return Ok(joined),
            // It is the right server, so its other addresses say the same.
            Ok(Err(error)) if error.is::<Refusal>() || error.is::<DeviceRequired>() => {
                return Err(error);
            }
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
    player: &dyn Player,
    now: u64,
    nickname: Option<&str>,
    chip: Option<&dyn Chip>,
) -> Result<Joined> {
    let addresses = resolve(host, port, allowed).await?;
    let mut connection = NodeConnection::open(addresses.as_slice()).await?;
    let mut started = connection.begin(target, now).await?;
    let key = player.key(target.server)?;
    // A server that does not check devices is not shown the chip.
    let chip = match (started.checks_device, chip) {
        (false, _) => None,
        (true, Some(chip)) => Some(chip),
        (true, None) => bail!(DeviceRequired),
    };
    let mut accepted = connection
        .sign_in(target, &started, player, nickname, chip)
        .await;
    if let (Some(chip), Err(error)) = (chip, &accepted)
        && error.is::<Unready>()
    {
        // The computer is new to this server. The attempt is used up.
        connection.enroll(chip).await?;
        started = connection.begin(target, now).await?;
        accepted = connection
            .sign_in(target, &started, player, nickname, Some(chip))
            .await;
    }
    let accepted = accepted.map_err(|error| match error.downcast::<Refused>() {
        Ok(Refused(reason)) => Refusal(reason).into(),
        Err(error) => error,
    })?;
    // This connection has been proven to end at the server.
    let certificate = tokio::time::timeout(EXTRA_TIMEOUT, connection.game_certificate()).await;
    let hubs = tokio::time::timeout(EXTRA_TIMEOUT, connection.hubs()).await;
    Ok(Joined {
        player: key,
        is_new: accepted.is_new,
        token: accepted.token,
        compat: started.compat,
        present: accepted.present,
        identity: started.identity,
        hubs: hubs.ok().and_then(Result::ok).unwrap_or_default(),
        door: accepted.door,
        game_certificate: certificate.ok().and_then(Result::ok),
    })
}

/// A connection to a node. Who is at the other end is known only after
/// [`Self::begin`].
pub struct NodeConnection(Connection);

/// The server has proven that this connection ends at it.
pub struct Started {
    pub attempt: Attempt,
    /// The signature of the server for the attempt.
    pub proof: [u8; 64],
    pub identity: Vec<Vec<u8>>,
    pub compat: Descriptor,
    /// The server lets in only computers that pass the device check.
    pub checks_device: bool,
}

/// The answer of the server to a player who has signed in.
#[derive(Debug, PartialEq, Eq)]
pub struct Accepted {
    pub is_new: bool,
    /// Who is in the test room.
    pub present: Vec<[u8; 32]>,
    pub token: Option<Token>,
    /// Set if the game is entered through the node.
    pub door: Option<Door>,
}

/// What the chip of the computer adds to a sign-in.
#[derive(Clone, Copy)]
pub struct DeviceProof<'a> {
    /// The name of the login key that the computer enrolled.
    pub key: &'a [u8],
    /// The signature of the login key over
    /// [`Attempt::device_message`].
    pub signature: &'a [u8],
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
        let checks_device = field(&answer, 5) == Some(&Value::Bool(true));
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
        let key = server_key(
            target.network,
            target.server,
            target.identity,
            &identity,
            now,
        )
        .map_err(Impostor::Identity)?;
        let proof = sized(signature)?;
        if !attempt.is_signed_by_node(&key, &proof) {
            bail!(Impostor::Proof);
        }
        Ok(Started {
            attempt,
            proof,
            identity,
            compat,
            checks_device,
        })
    }

    /// Answers the attempt as the player, and with the chip if there is one.
    async fn sign_in(
        &mut self,
        target: &Target<'_>,
        started: &Started,
        player: &dyn Player,
        nickname: Option<&str>,
        chip: Option<&dyn Chip>,
    ) -> Result<Accepted> {
        let attempt = &started.attempt;
        let key = player.key(attempt.server)?;
        let device = match chip {
            Some(chip) => Some((
                key_name(&chip.login_key()?),
                chip.sign(&attempt.device_message(&key))?,
            )),
            None => None,
        };
        let device = device.as_ref().map(|(name, signature)| DeviceProof {
            key: name,
            signature,
        });
        let signature = player.sign(&Question {
            attempt: attempt.clone(),
            proof: started.proof,
            known: target.identity.to_vec(),
            shown: started.identity.clone(),
        })?;
        self.finish_from(&attempt.server_nonce, &key, &signature, nickname, device)
            .await
    }

    /// Proves to the server that this computer has a hardware chip, and has
    /// the chip vouch for its login key. Returns the name of that key.
    pub async fn enroll(&mut self, chip: &dyn Chip) -> Result<Vec<u8>> {
        let mut certificates = chip.certificates()?.into_iter().map(Value::Bytes);
        let certificate = certificates.next().context("the chip has no certificate")?;
        let request = vec![
            certificate,
            Value::Array(certificates.collect()),
            Value::Bytes(chip.attestation_key()?),
        ];
        let begun = self.device("begin", request).await?;
        let [id, id_object, encrypted_secret, nonce] = fields(begun)?;
        let (id, id_object, encrypted_secret, nonce) = (
            bytes(id)?,
            bytes(id_object)?,
            bytes(encrypted_secret)?,
            bytes(nonce)?,
        );
        let secret = chip.activate(&id_object, &encrypted_secret)?;
        let (statement, signature) = chip.certify_login_key(&nonce)?;
        let answer = [id, secret, chip.login_key()?, statement, signature];
        let done = self
            .device("finish", answer.map(Value::Bytes).into())
            .await?;
        let [name] = fields(done)?;
        bytes(name)
    }

    async fn device(&mut self, step: &str, items: Vec<Value>) -> Result<Value> {
        let path = format!("/crustline/v1/device/{step}");
        let answer = self.0.post(&path, items, MAX_ANSWER).await;
        answer.map_err(|error| match error.downcast::<Refused>() {
            Ok(Refused(reason)) => Refusal(reason).into(),
            Err(error) => error,
        })
    }

    pub async fn finish(
        &mut self,
        server_nonce: &[u8; 32],
        player: &[u8; 32],
        signature: &[u8; 64],
        nickname: Option<&str>,
    ) -> Result<Accepted> {
        self.finish_from(server_nonce, player, signature, nickname, None)
            .await
    }

    /// As [`Self::finish`], with what the chip of the computer adds on a
    /// server that checks devices.
    pub async fn finish_from(
        &mut self,
        server_nonce: &[u8; 32],
        player: &[u8; 32],
        signature: &[u8; 64],
        nickname: Option<&str>,
        device: Option<DeviceProof<'_>>,
    ) -> Result<Accepted> {
        let bytes = [server_nonce.as_slice(), player, signature];
        let mut items: Vec<_> = bytes.map(|bytes| Value::Bytes(bytes.to_vec())).into();
        match device {
            None => items.extend(nickname.map(Value::text)),
            // The place of the nickname is kept, so that the server can tell
            // the two apart.
            Some(device) => {
                items.push(nickname.map_or(Value::Null, Value::text));
                let proof = [device.key, device.signature];
                items.push(Value::Array(
                    proof.map(|part| Value::Bytes(part.to_vec())).into(),
                ));
            }
        }
        let answer = self.post("finish", items).await?;
        let pass = field(&answer, 4).and_then(Pass::from_value);
        let door = pass.map(|pass| Door::new(self.0.peer().ip(), pass));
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
            door,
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

    /// By what the game recognizes the game server. Ask only after
    /// [`Self::begin`]: before, somebody else may answer.
    pub async fn game_certificate(&mut self) -> Result<GameCertificate> {
        let path = "/crustline/v1/game-certificate";
        let answer = self.0.get(path, MAX_ANSWER).await?;
        GameCertificate::from_value(answer).context(MALFORMED)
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
    let key = server_key(target.network, target.server, target.identity, shown, now)
        .map_err(Impostor::Identity)?;
    if attempt.is_signed_by_node(&key, signature) {
        Ok(())
    } else {
        Err(Impostor::Proof)
    }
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

fn field(value: &Value, key: u64) -> Option<&Value> {
    let Value::Map(entries) = value else {
        return None;
    };
    let found = entries.iter().find(|(name, _)| *name == Value::Uint(key));
    found.map(|(_, value)| value)
}

fn bytes(value: Value) -> Result<Vec<u8>> {
    match value {
        Value::Bytes(bytes) => Ok(bytes),
        _ => bail!(MALFORMED),
    }
}

fn sized<const N: usize>(value: Value) -> Result<[u8; N]> {
    match value {
        Value::Bytes(bytes) => bytes.try_into().ok().context(MALFORMED),
        _ => bail!(MALFORMED),
    }
}
