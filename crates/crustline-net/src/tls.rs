//! TLS 1.3 with self-signed certificates.
//!
//! A certificate only separates connections from each other. Who is at the
//! other end is proven afterwards, by a signature over the key of the
//! certificate. That proof is up to the caller.

use std::fmt;
use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use crustline_core::cbor::{self, Value};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::client::conn::http2::{self, SendRequest};
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rcgen::PublicKeyData;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::{ClientConfig, DigitallySignedStruct, ServerConfig, SignatureScheme};
use sha2::{Digest, Sha256};
use tokio::net::{TcpStream, ToSocketAddrs};
use tokio::task::JoinHandle;
use tokio_rustls::client::TlsStream;
use tokio_rustls::{TlsAcceptor, TlsConnector, server};

use crate::private_file;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// SHA-256 of the `SubjectPublicKeyInfo` of a certificate. Identifies the
/// other end of a connection until its operator is known.
pub type Channel = [u8; 32];

/// The certificate of a program that accepts connections.
#[derive(Clone)]
pub struct Certificate {
    acceptor: TlsAcceptor,
    channel: Channel,
}

impl Certificate {
    /// Creates a certificate with a new key. Because every connection is
    /// proven anew, nothing has to be kept from one start to the next.
    pub fn generate() -> Result<Self> {
        Self::with_key(&rcgen::KeyPair::generate()?)
    }

    /// Creates a certificate with the key in a file, and the file if there is
    /// none. For a program that others recognize by its [`Channel`].
    pub fn open(path: &Path) -> Result<Self> {
        let key = match std::fs::read(path) {
            Ok(bytes) => rcgen::KeyPair::try_from(bytes)
                .with_context(|| format!("{} is damaged", path.display()))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let key = rcgen::KeyPair::generate()?;
                private_file::write(path, key.serialized_der())?;
                key
            }
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        Self::with_key(&key)
    }

    fn with_key(key: &rcgen::KeyPair) -> Result<Self> {
        let certificate = rcgen::CertificateParams::default().self_signed(key)?;
        let private = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let mut config = ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(vec![certificate.der().clone()], private)?;
        config.alpn_protocols = alpn();
        Ok(Self {
            acceptor: TlsAcceptor::from(Arc::new(config)),
            channel: Sha256::digest(key.subject_public_key_info()).into(),
        })
    }

    pub fn channel(&self) -> Channel {
        self.channel
    }

    /// For protocols other than TLS over TCP.
    pub fn config(&self) -> ServerConfig {
        self.acceptor.config().as_ref().clone()
    }

    /// Encrypts a connection that somebody has opened.
    pub async fn accept(&self, stream: TcpStream) -> io::Result<server::TlsStream<TcpStream>> {
        self.acceptor.accept(stream).await
    }
}

/// Connects without knowing who is at the other end. For an address that a
/// stranger chose, pass what [`crate::outgoing::resolve`] returned.
pub async fn connect(address: impl ToSocketAddrs) -> Result<(TlsStream<TcpStream>, Channel)> {
    let connect = async {
        let stream = TcpStream::connect(address).await?;
        stream.set_nodelay(true)?;
        // The certificate has no useful name, and the server ignores this one.
        let name = ServerName::try_from("crustline.invalid")?;
        let connector = TlsConnector::from(Arc::new(client_config(None)?));
        let stream = connector.connect(name, stream).await?;
        let certificates = stream.get_ref().1.peer_certificates();
        let certificate = certificates
            .and_then(<[_]>::first)
            .context("the other side has no certificate")?;
        let channel = channel_of(certificate)?;
        Ok((stream, channel))
    };
    tokio::time::timeout(CONNECT_TIMEOUT, connect)
        .await
        .context("the connection takes too long")?
}

/// A single HTTP/2 connection, so that a proof covers everything on it.
pub struct Connection {
    requests: SendRequest<Full<Bytes>>,
    peer: SocketAddr,
    channel: Channel,
    task: JoinHandle<()>,
}

impl Connection {
    pub async fn open(address: impl ToSocketAddrs) -> Result<Self> {
        let (stream, channel) = connect(address).await?;
        let peer = stream.get_ref().0.peer_addr()?;
        let (requests, connection) =
            http2::handshake(TokioExecutor::new(), TokioIo::new(stream)).await?;
        let task = tokio::spawn(async move { drop(connection.await) });
        Ok(Self {
            requests,
            peer,
            channel,
            task,
        })
    }

    pub fn channel(&self) -> Channel {
        self.channel
    }

    /// The address of the other end.
    pub fn peer(&self) -> SocketAddr {
        self.peer
    }

    /// Sends a CBOR array and reads a CBOR answer of limited size.
    pub async fn post(&mut self, path: &str, items: Vec<Value>, limit: usize) -> Result<Value> {
        let body = cbor::encode(&Value::Array(items));
        self.send(Method::POST, path, body, limit).await
    }

    /// Reads a CBOR answer of limited size.
    pub async fn get(&mut self, path: &str, limit: usize) -> Result<Value> {
        self.send(Method::GET, path, Vec::new(), limit).await
    }

    async fn send(
        &mut self,
        method: Method,
        path: &str,
        body: Vec<u8>,
        limit: usize,
    ) -> Result<Value> {
        let request = Request::builder()
            .method(method)
            .uri(format!("https://crustline.invalid{path}"))
            .header("content-type", "application/cbor")
            .body(Full::new(body.into()))?;
        self.requests.ready().await?;
        let response = self.requests.send_request(request).await?;
        let status = response.status();
        let body = Limited::new(response.into_body(), limit)
            .collect()
            .await
            .map_err(|error| anyhow::anyhow!("cannot read the answer: {error}"))?
            .to_bytes();
        if status == StatusCode::FORBIDDEN {
            let reason = String::from_utf8_lossy(&body).escape_debug().to_string();
            bail!(Refused(reason));
        }
        if status == StatusCode::PRECONDITION_REQUIRED {
            let reason = String::from_utf8_lossy(&body).escape_debug().to_string();
            bail!(Unready(reason));
        }
        ensure!(status.is_success(), "the other side answered {status}");
        cbor::decode(&body).ok().context("the answer is malformed")
    }
}

/// The other side understood the request and does not want it. The text is from
/// the other side, without characters that could harm a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused(pub String);

/// The other side needs something else to be done first, after which the same
/// request can succeed. The text is from the other side, without characters
/// that could harm a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unready(pub String);

impl fmt::Display for Unready {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the other side is not ready for this: {}", self.0)
    }
}

impl std::error::Error for Unready {}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the other side refused: {}", self.0)
    }
}

impl std::error::Error for Refused {}

impl Drop for Connection {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// With a `channel`, only its certificate is accepted.
pub fn client_config(channel: Option<Channel>) -> Result<ClientConfig> {
    let provider = provider();
    let verifier = Verifier {
        provider: provider.clone(),
        channel,
    };
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    config.alpn_protocols = alpn();
    Ok(config)
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

fn alpn() -> Vec<Vec<u8>> {
    vec![b"h2".to_vec(), b"http/1.1".to_vec()]
}

fn channel_of(certificate: &CertificateDer<'_>) -> Result<Channel, rustls::Error> {
    let certificate = ParsedCertificate::try_from(certificate)?;
    Ok(Sha256::digest(certificate.subject_public_key_info()).into())
}

/// Asks no authority. The other end must possess the key of its certificate,
/// and the certificate must be the expected one if there is one.
#[derive(Debug)]
struct Verifier {
    provider: Arc<CryptoProvider>,
    channel: Option<Channel>,
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let channel = channel_of(end_entity)?;
        if self.channel.is_some_and(|expected| expected != channel) {
            return Err(rustls::CertificateError::ApplicationVerificationFailure.into());
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls12_signature(message, cert, dss, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, cert, dss, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        let algorithms = &self.provider.signature_verification_algorithms;
        algorithms.supported_schemes()
    }
}
