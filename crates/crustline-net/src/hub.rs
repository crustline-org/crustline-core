//! Requests to a Hub, sent only after the Hub has proven its identity.

use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use crustline_core::picture::{Picture, PictureHash, Size};
use crustline_core::record::{Network, SubjectId};
use reqwest::{Client, ClientBuilder, RequestBuilder, Response, StatusCode, Url, header, redirect};
use tokio::sync::Mutex;

use crate::hello;
use crate::tls::{Channel, Connection, client_config};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Longest pause within an answer. Some networks let a connection start and
/// then stall it, which looks like a slow Hub.
const STALL_TIMEOUT: Duration = Duration::from_secs(3);
/// For one request with its whole answer.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// How often a request is repeated for a Hub that has no time.
const MAX_WAITS: usize = 5;
const MIN_WAIT: Duration = Duration::from_secs(1);
const MAX_WAIT: Duration = Duration::from_secs(5);
/// No honest answer is larger. Bounds the memory that a Hub can occupy.
const MAX_ANSWER: usize = 256 * 1024;

/// Where a Hub is and, if known, which one it is:
/// `https://192.0.2.1:8443#<HubID>`.
///
/// Without a HubID, whoever answers is accepted. Records are still verified,
/// but an impostor could leave some out. `http://` is possible only within
/// one machine, for example behind another server that handles TLS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubAddress {
    url: Url,
    host: String,
    port: u16,
    is_encrypted: bool,
    id: Option<SubjectId>,
}

impl FromStr for HubAddress {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        let mut url = Url::parse(text)?;
        let id = url.fragment().map(|id| {
            let mut bytes = [0; 32];
            hex::decode_to_slice(id, &mut bytes)
                .context("the part after # must be a HubID of 64 hexadecimal digits")?;
            Ok::<_, anyhow::Error>(SubjectId(bytes))
        });
        let id = id.transpose()?;
        url.set_fragment(None);
        ensure!(
            url.path() == "/" && url.query().is_none() && url.username().is_empty(),
            "expected only a host and a port"
        );
        let host = url.host_str().context("the host is missing")?;
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        let is_encrypted = match url.scheme() {
            "https" => true,
            "http" => {
                let is_local =
                    host == "localhost" || host.parse().is_ok_and(|ip: IpAddr| ip.is_loopback());
                ensure!(
                    is_local,
                    "http is allowed only within one machine; use https"
                );
                ensure!(id.is_none(), "a Hub cannot prove its HubID over http");
                false
            }
            _ => anyhow::bail!("expected an address that starts with https://"),
        };
        Ok(Self {
            port: url.port_or_known_default().context("the port is missing")?,
            url,
            host,
            is_encrypted,
            id,
        })
    }
}

impl HubAddress {
    /// The address of a Hub that serves HTTPS, from separate parts that may
    /// come from a stranger.
    pub fn from_parts(host: &str, port: u16) -> Result<Self> {
        let bracketed = match host.parse() {
            Ok(IpAddr::V6(ip)) => format!("[{ip}]"),
            _ => host.to_owned(),
        };
        let address: Self = format!("https://{bracketed}:{port}").parse()?;
        // Anything else would be a host that only looks like the given one.
        let is_same = match host.parse::<IpAddr>() {
            Ok(ip) => address.host.parse() == Ok(ip),
            Err(_) => address.host.eq_ignore_ascii_case(host),
        };
        ensure!(is_same && address.port == port, "the host is malformed");
        Ok(address)
    }

    /// A name or an IP address, without brackets.
    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Without encryption, a Hub cannot prove who it is.
    pub fn is_encrypted(&self) -> bool {
        self.is_encrypted
    }

    pub fn id(&self) -> Option<SubjectId> {
        self.id
    }

    pub fn with_id(self, id: SubjectId) -> Self {
        Self {
            id: Some(id),
            ..self
        }
    }

    /// The address as it is entered, with the HubID if it is known.
    pub fn to_full_text(&self) -> String {
        match self.id {
            Some(id) => format!("{self}#{}", hex::encode(id.0)),
            None => self.to_string(),
        }
    }
}

/// Without the HubID.
impl fmt::Display for HubAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.url.as_str().trim_end_matches('/'))
    }
}

pub struct HubConnector {
    address: HubAddress,
    /// Where requests go. Not the address of the Hub if something in between
    /// forwards them.
    base: Url,
    network: Network,
    /// Where to connect, if the host must not be looked up again.
    resolved: Option<Vec<SocketAddr>>,
    /// Who answered the first time. A later change is refused.
    proven: OnceLock<SubjectId>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The certificate that the Hub has proven to be its own.
    channel: Option<Channel>,
    /// Accepts only the certificate that the Hub has proven to be its own.
    client: Option<Client>,
}

impl HubConnector {
    pub fn new(address: HubAddress, network: Network) -> Self {
        Self {
            base: address.url.clone(),
            address,
            network,
            resolved: None,
            proven: OnceLock::new(),
            state: Mutex::default(),
        }
    }

    /// For an address that a stranger chose. `resolved` is what
    /// [`crate::outgoing::resolve`] returned for it. All connections go there,
    /// even if the name leads elsewhere later.
    pub fn new_resolved(address: HubAddress, network: Network, resolved: Vec<SocketAddr>) -> Self {
        Self {
            resolved: Some(resolved),
            ..Self::new(address, network)
        }
    }

    /// For a program on this machine that forwards all connections to the Hub.
    /// Nothing is sent to the address of the Hub itself, and its name is not
    /// looked up.
    pub fn new_forwarded(address: HubAddress, network: Network, by: SocketAddr) -> Result<Self> {
        ensure!(address.is_encrypted, "the Hub cannot prove its identity");
        Ok(Self {
            base: Url::parse(&format!("https://{by}"))?,
            resolved: Some(vec![by]),
            ..Self::new(address, network)
        })
    }

    pub fn address(&self) -> &HubAddress {
        &self.address
    }

    /// The identity that the Hub has proven, or the one it has to prove.
    pub fn id(&self) -> Option<SubjectId> {
        self.proven_id().or(self.address.id)
    }

    /// `None` if the Hub has not proven its identity yet.
    pub fn proven_id(&self) -> Option<SubjectId> {
        self.proven.get().copied()
    }

    pub async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Option<Vec<u8>>> {
        let url = self.url(path)?;
        self.send(|client| client.get(url.clone()).query(query))
            .await
    }

    /// Sends CBOR. The request may arrive twice, so repeating it must be
    /// harmless.
    pub async fn post(&self, path: &str, body: Vec<u8>) -> Result<Option<Vec<u8>>> {
        let url = self.url(path)?;
        self.send(|client| {
            client
                .post(url.clone())
                .header("content-type", "application/cbor")
                .body(body.clone())
        })
        .await
    }

    /// `None` if the Hub does not have the picture, or gives something else.
    pub async fn picture(&self, hash: PictureHash, size: Size) -> Result<Option<Picture>> {
        let path = format!("pictures/{}", hex::encode(hash.0));
        let bytes = self.get(&path, &[]).await?;
        let picture = bytes.and_then(|bytes| Picture::new(bytes, size).ok());
        Ok(picture.filter(|picture| picture.hash() == hash))
    }

    /// Returns a client that talks only to this Hub, after a request that
    /// makes sure that it still has the same certificate. The client has no
    /// time limits except for connecting.
    pub async fn connect(&self) -> Result<Client> {
        self.get("info", &[]).await?;
        let channel = self.state.lock().await.channel;
        Ok(self
            .builder()
            .tls_backend_preconfigured(client_config(channel)?)
            .build()?)
    }

    /// The address of something that the Hub serves.
    pub fn url(&self, path: &str) -> Result<Url> {
        Ok(self.base.join(&format!("/crustline/v1/{path}"))?)
    }

    /// Returns `None` if the Hub does not have what was asked for.
    async fn send(&self, request: impl Fn(&Client) -> RequestBuilder) -> Result<Option<Vec<u8>>> {
        let (client, is_new) = self.client().await?;
        match exchange(request(&client)).await {
            // The connection has broken or stalled. A new one may work, and if
            // the Hub has restarted, it has to prove its new certificate.
            Err(error) if !is_new && error.is::<reqwest::Error>() => {
                self.state.lock().await.client = None;
                let (client, _) = self.client().await?;
                exchange(request(&client)).await
            }
            result => result,
        }
    }

    /// Returns the client and whether it was made just now.
    async fn client(&self) -> Result<(Client, bool)> {
        let mut state = self.state.lock().await;
        if let Some(client) = &state.client {
            return Ok((client.clone(), false));
        }
        let builder = self
            .builder()
            .read_timeout(STALL_TIMEOUT)
            .timeout(REQUEST_TIMEOUT);
        if self.address.is_encrypted {
            let prove = async {
                let mut connection = match &self.resolved {
                    Some(resolved) => Connection::open(&resolved[..]).await?,
                    None => {
                        Connection::open((self.address.host.as_str(), self.address.port)).await?
                    }
                };
                let id = hello::verify(&mut connection, self.network, self.id()).await?;
                Ok::<_, anyhow::Error>((id, connection.channel()))
            };
            let (id, channel) = tokio::time::timeout(2 * CONNECT_TIMEOUT, prove)
                .await
                .context("the Hub does not prove its identity in time")??;
            // The lock is held, so nobody else sets it.
            self.proven.get_or_init(|| id);
            state.channel = Some(channel);
        }
        let client = builder
            .tls_backend_preconfigured(client_config(state.channel)?)
            .build()?;
        state.client = Some(client.clone());
        Ok((client, true))
    }

    fn builder(&self) -> ClientBuilder {
        let builder = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            // A Hub must not send this program to other addresses.
            .redirect(redirect::Policy::none())
            .no_proxy();
        match &self.resolved {
            Some(resolved) => builder.resolve_to_addrs(&self.address.host, resolved),
            None => builder,
        }
    }
}

/// Waits if the Hub has no time for this sender at the moment.
async fn send_patiently(request: RequestBuilder) -> Result<Response> {
    for _ in 0..MAX_WAITS {
        let Some(copy) = request.try_clone() else {
            break;
        };
        let response = copy.send().await?;
        if response.status() != StatusCode::TOO_MANY_REQUESTS {
            return Ok(response);
        }
        let wait = response.headers().get(header::RETRY_AFTER);
        let wait = wait.and_then(|wait| wait.to_str().ok()?.parse().ok());
        let wait = Duration::from_secs(wait.unwrap_or(1));
        tokio::time::sleep(wait.clamp(MIN_WAIT, MAX_WAIT)).await;
    }
    Ok(request.send().await?)
}

async fn exchange(request: RequestBuilder) -> Result<Option<Vec<u8>>> {
    let mut response = send_patiently(request).await?;
    let status = response.status();
    if status == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    // Unlike `error_for_status`, this also refuses redirects.
    ensure!(status.is_success(), "the Hub answered {status}");
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            body.len() + chunk.len() <= MAX_ANSWER,
            "the answer of the Hub is too large"
        );
        body.extend_from_slice(&chunk);
    }
    Ok(Some(body))
}
