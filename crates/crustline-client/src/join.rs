//! Signs a player in to a server, directly and without any Hub.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use crustline_core::Code;
use crustline_core::announcement::{Endpoint, Purpose, Transport};
use crustline_core::cbor::{self, Value};
use crustline_core::join::{Attempt, player_key};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};
use crustline_core::verifier::Verifier;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::client::conn::http2::{self, SendRequest};
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::{DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;
use tokio::task::JoinHandle;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

/// The slot whose key speaks for the server.
const SLOT: &str = "node";
/// For a complete attempt with one address.
const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ANSWER: usize = 64 * 1024;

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
    /// Everybody in the test room.
    pub present: Vec<[u8; 32]>,
    /// The identity records that the server showed.
    pub identity: Vec<Vec<u8>>,
}

/// Tries the addresses of a server in the order it prefers.
pub async fn join(
    target: &Target<'_>,
    endpoints: &[Endpoint],
    secret: &Entropy,
    now: u64,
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
        let attempt = join_at(target, host, *port, secret, now);
        match tokio::time::timeout(TIMEOUT, attempt).await {
            Ok(Ok(joined)) => return Ok(joined),
            Ok(Err(error)) => last = Some(error),
            Err(_) => last = Some(anyhow::anyhow!("the server does not answer")),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("the server has no address for sign-in")))
}

async fn join_at(
    target: &Target<'_>,
    host: &str,
    port: u16,
    secret: &Entropy,
    now: u64,
) -> Result<Joined> {
    let mut connection = NodeConnection::open(host, port).await?;
    let started = connection.begin(target, now).await?;
    let key = player_key(secret, target.server);
    let player = key.verifying_key().to_bytes();
    let signature = started.attempt.sign_as_player(&key);
    let (is_new, present) = connection
        .finish(&started.attempt.server_nonce, &player, &signature)
        .await?;
    Ok(Joined {
        player,
        is_new,
        present,
        identity: started.identity,
    })
}

/// Opens an encrypted connection without knowing who is at the other end.
pub async fn connect(host: &str, port: u16) -> Result<TlsStream<TcpStream>> {
    let stream = TcpStream::connect((host, port)).await?;
    stream.set_nodelay(true)?;
    // The certificate has no useful name, and the server ignores this one.
    let name = ServerName::try_from("node.invalid")?;
    let tls = TlsConnector::from(tls_config()?);
    Ok(tls.connect(name, stream).await?)
}

/// An encrypted connection. Who is at the other end is known only after
/// [`Self::begin`].
pub struct NodeConnection {
    requests: SendRequest<Full<Bytes>>,
    channel: [u8; 32],
    task: JoinHandle<()>,
}

/// The server has proven that this connection ends at it.
pub struct Started {
    pub attempt: Attempt,
    pub identity: Vec<Vec<u8>>,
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

impl NodeConnection {
    pub async fn open(host: &str, port: u16) -> Result<Self> {
        let stream = connect(host, port).await?;
        let certificate = stream
            .get_ref()
            .1
            .peer_certificates()
            .and_then(<[_]>::first)
            .context("the server has no certificate")?;
        let certificate = ParsedCertificate::try_from(certificate)?;
        let channel = Sha256::digest(certificate.subject_public_key_info()).into();
        let (requests, connection) =
            http2::handshake(TokioExecutor::new(), TokioIo::new(stream)).await?;
        let task = tokio::spawn(async move { drop(connection.await) });
        Ok(Self {
            requests,
            channel,
            task,
        })
    }

    /// Verifies that the connection ends at the expected server.
    pub async fn begin(&mut self, target: &Target<'_>, now: u64) -> Result<Started> {
        let mut client_nonce = [0; 32];
        getrandom::fill(&mut client_nonce)
            .map_err(|error| anyhow::anyhow!("no random numbers: {error}"))?;
        let answer = self.post("begin", &[&client_nonce]).await?;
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
            network: target.network,
            server: target.server,
            client_nonce,
            server_nonce: sized(server_nonce)?,
            channel: self.channel,
            expires,
        };
        let key = server_key(target, &identity, now).map_err(Impostor::Identity)?;
        if !attempt.is_signed_by_node(&key, &sized(signature)?) {
            bail!(Impostor::Proof);
        }
        Ok(Started { attempt, identity })
    }

    /// Returns whether the player is new, and who is in the test room.
    pub async fn finish(
        &mut self,
        server_nonce: &[u8; 32],
        player: &[u8; 32],
        signature: &[u8; 64],
    ) -> Result<(bool, Vec<[u8; 32]>)> {
        let answer = self
            .post("finish", &[server_nonce, player, signature])
            .await?;
        let [Value::Bool(is_new), Value::Array(present)] = fields(answer)? else {
            bail!(MALFORMED);
        };
        let present = present.into_iter().map(sized).collect::<Result<_>>()?;
        Ok((is_new, present))
    }

    async fn post(&mut self, step: &str, fields: &[&[u8]]) -> Result<Value> {
        let fields = fields.iter().map(|field| Value::Bytes(field.to_vec()));
        let body = cbor::encode(&Value::Array(fields.collect()));
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!("https://node.invalid/crustline/v1/join/{step}"))
            .header("content-type", "application/cbor")
            .body(Full::new(body.into()))?;
        self.requests.ready().await?;
        let response = self.requests.send_request(request).await?;
        let status = response.status();
        let body = Limited::new(response.into_body(), MAX_ANSWER)
            .collect()
            .await
            .map_err(|error| anyhow::anyhow!("cannot read the answer: {error}"))?
            .to_bytes();
        ensure!(
            status != StatusCode::FORBIDDEN,
            "the server refused the sign-in: {}",
            String::from_utf8_lossy(&body).escape_debug()
        );
        ensure!(status.is_success(), "the server answered {status}");
        cbor::decode(&body).ok().context(MALFORMED)
    }
}

impl Drop for NodeConnection {
    fn drop(&mut self) {
        self.task.abort();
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
    identity.working_key(SLOT, now).copied()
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

fn tls_config() -> Result<Arc<rustls::ClientConfig>> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
        .with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec()];
    Ok(Arc::new(config))
}

/// Accepts every certificate, because there is no authority to ask. That the
/// certificate belongs to the server is proven in [`NodeConnection::begin`].
/// The other end must still possess the key of the certificate.
#[derive(Debug)]
struct AnyCertificate(Arc<CryptoProvider>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.0.signature_verification_algorithms;
        verify_tls12_signature(message, cert, dss, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.0.signature_verification_algorithms;
        verify_tls13_signature(message, cert, dss, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
