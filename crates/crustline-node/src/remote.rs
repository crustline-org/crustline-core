//! The link to a panel on another machine, for owners who do not want to run
//! one themselves.
//!
//! The node connects to the panel and keeps asking what there is to do, so no
//! port has to be open for it. The panel can do only what
//! [`Panel::remote_router`] answers: see the players, ban them, and change the
//! card of the server. It cannot run programs, read files, or install versions.
//!
//! 1. `begin` gives a random number.
//! 2. `open` proves with the working key which server this is, and gives a
//!    session.
//! 3. `poll` hands over answers and waits for the next requests.
//!
//! What is known about players and bans stays on this machine. If the panel is
//! away, nothing changes here.

use std::net::IpAddr;
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use crustline_core::record::{Network, SubjectId};
use crustline_core::remote_panel::Opening;
use crustline_net::identity::LocalIdentity;
use ed25519_dalek::SigningKey;
use http_body_util::{BodyExt, Limited};
use reqwest::{Client, Url, redirect};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tower::ServiceExt;

use crate::panel::Panel;

const PATH: &str = "/crustline/v1/panel/";
/// The panel holds a request for at most half of this.
const PATIENCE: Duration = Duration::from_secs(60);
/// For the last answers before the node stops.
const FAREWELL: Duration = Duration::from_secs(2);
const FIRST_PAUSE: Duration = Duration::from_secs(5);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// A picture for the card fits.
const MAX_MESSAGE: usize = 512 * 1024;

/// Who this server is, and to which panel it belongs.
pub struct Remote {
    /// `https://panel.example`, without a slash at the end.
    panel: String,
    network: Network,
    server: SubjectId,
    key: SigningKey,
    records: Vec<String>,
    client: Client,
    session: Mutex<Option<String>>,
}

#[derive(Serialize)]
struct Nothing {}

#[derive(Deserialize)]
struct Beginning {
    nonce: String,
    /// From where the panel sees this machine. Panels may leave it out.
    #[serde(default)]
    address: Option<IpAddr>,
}

#[derive(Serialize)]
struct Proof<'a> {
    nonce: &'a str,
    network: String,
    records: &'a [String],
    signature: String,
    version: &'static str,
}

#[derive(Deserialize)]
struct Session {
    session: String,
}

#[derive(Deserialize)]
struct Requests {
    requests: Vec<PanelRequest>,
}

#[derive(Deserialize)]
struct PanelRequest {
    id: u64,
    method: String,
    path: String,
    #[serde(default)]
    body: Option<serde_json::Value>,
}

#[derive(Serialize)]
struct Answers {
    answers: Vec<PanelAnswer>,
}

#[derive(Clone, Serialize)]
struct PanelAnswer {
    id: u64,
    status: u16,
    body: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Link {
    link: String,
}

/// Checks the address of a panel. Only a program on this machine may be reached
/// without encryption, which is for tests.
pub fn origin(address: &str) -> Result<String> {
    let url: Url = address.parse().context("this is not an address")?;
    let is_local = matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && is_local),
        "it has to start with https://"
    );
    ensure!(
        url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
            && url.username().is_empty()
            && url.password().is_none(),
        "it must have only a domain, such as https://panel.example"
    );
    Ok(url.origin().ascii_serialization())
}

/// The address of this machine that a panel sees, if it says so.
pub async fn seen_address(panel: &str) -> Result<Option<IpAddr>> {
    let panel = origin(panel)?;
    let client = client(&panel)?;
    let answer: Beginning = post(&client, &panel, "begin", None, &Nothing {}).await?;
    Ok(answer.address)
}

/// What an owner has answered on the page of the panel, see [`report`].
#[derive(Debug, Deserialize)]
pub struct Reply {
    /// Whether the page with this code exists.
    pub is_known: bool,
    #[serde(default)]
    pub answer: Option<serde_json::Value>,
}

/// Tells the page of the panel how the installation goes. If the message has a
/// question, the panel waits for a while for the answer.
pub async fn report(panel: &str, message: &impl Serialize) -> Result<Reply> {
    let client = client(panel)?;
    post(&client, panel, "setup", None, message).await
}

/// Where the panel is was decided by the owner, not by an answer.
fn client(panel: &str) -> Result<Client> {
    let client = Client::builder()
        .redirect(redirect::Policy::none())
        .timeout(PATIENCE);
    // Only a panel on this machine, see [`origin`].
    let client = if panel.starts_with("http://") {
        client.no_proxy()
    } else {
        client
    };
    Ok(client.build()?)
}

async fn post<T: DeserializeOwned>(
    client: &Client,
    panel: &str,
    path: &str,
    session: Option<&str>,
    body: &impl Serialize,
) -> Result<T> {
    let url = format!("{panel}{PATH}{path}");
    let mut request = client.post(url).body(serde_json::to_vec(body)?);
    request = request.header(header::CONTENT_TYPE, "application/json");
    if let Some(session) = session {
        request = request.bearer_auth(session);
    }
    let mut answer = request.send().await?;
    let status = answer.status();
    if !status.is_success() {
        bail!("it answered {status}");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = answer.chunk().await? {
        ensure!(bytes.len() + chunk.len() <= MAX_MESSAGE, "it sent too much");
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).context("its answer is malformed")
}

impl Remote {
    pub fn new(address: &str, identity: &LocalIdentity) -> Result<Self> {
        let panel = origin(address).with_context(|| format!("the panel {address:?}"))?;
        Ok(Self {
            network: identity.network(),
            server: identity.id(),
            key: identity.key().clone(),
            records: identity
                .records()
                .map(|record| hex::encode(record.wire()))
                .into(),
            client: client(&panel)?,
            panel,
            session: Mutex::default(),
        })
    }

    pub fn address(&self) -> &str {
        &self.panel
    }

    /// A link with which the owner takes over the server in the panel.
    pub async fn link(&self) -> Result<String> {
        let session = self.session();
        let session = session.context("there is no connection to the panel yet")?;
        let Link { link } = self.post("link", Some(&session), &Nothing {}).await?;
        ensure!(
            link.starts_with(&format!("{}/", self.panel)) && !link.contains(char::is_control),
            "the panel gave a link to somewhere else"
        );
        Ok(link)
    }

    fn session(&self) -> Option<String> {
        let session = self.session.lock();
        session.unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn set_session(&self, session: Option<String>) {
        *self.session.lock().unwrap_or_else(PoisonError::into_inner) = session;
    }

    /// Keeps the link until `stop` completes.
    pub async fn run(&self, panel: Arc<Panel>, stop: impl Future<Output = ()>) {
        let router = panel.remote_router();
        let mut stop = pin!(stop);
        let mut answers = Vec::new();
        let mut pause = FIRST_PAUSE;
        let mut is_told = false;
        loop {
            let was_open = match self.stay(&router, &mut answers, stop.as_mut()).await {
                Ok(()) => break,
                Err(error) => {
                    let was_open = self.session().is_some();
                    if was_open || !is_told {
                        eprintln!("no connection to the panel {}: {error:#}", self.panel);
                        is_told = true;
                    }
                    was_open
                }
            };
            if was_open {
                pause = FIRST_PAUSE;
            }
            self.set_session(None);
            tokio::select! {
                () = tokio::time::sleep(pause) => {}
                () = &mut stop => break,
            }
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
        // The panel waits for the answer to the request that restarts the node.
        if let Some(session) = self.session()
            && !answers.is_empty()
        {
            let answers = Answers { answers };
            let farewell = self.post::<serde_json::Value>("leave", Some(&session), &answers);
            let _ = tokio::time::timeout(FAREWELL, farewell).await;
        }
        self.set_session(None);
    }

    /// Opens a session and stays in it until something fails or `stop`
    /// completes. What is left in `answers` then has not reached the panel.
    async fn stay(
        &self,
        router: &Router,
        answers: &mut Vec<PanelAnswer>,
        mut stop: Pin<&mut impl Future<Output = ()>>,
    ) -> Result<()> {
        // Those of an earlier session are of no use to a new one.
        answers.clear();
        let session = tokio::select! {
            session = self.open() => session?,
            () = &mut stop => return Ok(()),
        };
        println!("connected to the panel {}", self.panel);
        self.set_session(Some(session.clone()));
        loop {
            // They stay in the list until the panel has them.
            let sent = Answers {
                answers: answers.clone(),
            };
            let Requests { requests } = tokio::select! {
                requests = self.post("poll", Some(&session), &sent) => requests?,
                () = &mut stop => return Ok(()),
            };
            answers.clear();
            // Not cut short: a request may be what stops the node, and the
            // panel should hear that it was done.
            for request in requests {
                answers.push(ask(router, request).await);
            }
        }
    }

    async fn open(&self) -> Result<String> {
        let Beginning { nonce, .. } = self.post("begin", None, &Nothing {}).await?;
        let mut bytes = [0; 32];
        hex::decode_to_slice(&nonce, &mut bytes).context("the panel gave no random number")?;
        let opening = Opening {
            network: self.network,
            server: self.server,
            nonce: bytes,
            panel: self.panel.clone(),
        };
        let proof = Proof {
            nonce: &nonce,
            network: hex::encode(self.network.0),
            records: &self.records,
            signature: hex::encode(opening.sign(&self.key)),
            version: env!("CARGO_PKG_VERSION"),
        };
        let Session { session } = self.post("open", None, &proof).await?;
        Ok(session)
    }

    async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        session: Option<&str>,
        body: &impl Serialize,
    ) -> Result<T> {
        post(&self.client, &self.panel, path, session, body).await
    }
}

/// Lets the panel in this program answer, as if its page had asked.
async fn ask(router: &Router, request: PanelRequest) -> PanelAnswer {
    let id = request.id;
    if request.method != "GET" {
        println!(
            "the remote panel asks for {} {:?}",
            request.method, request.path
        );
    }
    let answer = async {
        let body = match &request.body {
            Some(body) => Body::from(serde_json::to_vec(body)?),
            None => Body::empty(),
        };
        let request = Request::builder()
            .method(request.method.as_str())
            .uri(&request.path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(body)?;
        let answer = router.clone().oneshot(request).await?;
        let status = answer.status();
        let body = Limited::new(answer.into_body(), MAX_MESSAGE).collect();
        let body = body.await.map_err(|error| anyhow::anyhow!(error))?;
        anyhow::Ok((status, serde_json::from_slice(&body.to_bytes()).ok()))
    };
    let (status, body) = answer.await.unwrap_or((StatusCode::BAD_REQUEST, None));
    PanelAnswer {
        id,
        status: status.as_u16(),
        body,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_is_named_by_its_domain() {
        assert_eq!(
            origin("https://panel.example/").unwrap(),
            "https://panel.example"
        );
        assert_eq!(
            origin("http://127.0.0.1:8080").unwrap(),
            "http://127.0.0.1:8080"
        );
        for wrong in [
            "panel.example",
            "http://panel.example",
            "https://panel.example/here",
            "https://user@panel.example",
            "https://panel.example/?a=b",
            "ftp://panel.example",
        ] {
            assert!(origin(wrong).is_err(), "{wrong}");
        }
    }
}
