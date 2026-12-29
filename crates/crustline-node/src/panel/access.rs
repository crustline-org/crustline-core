//! Who may use the panel.
//!
//! 1. The node writes a secret to a file that only its own user can read.
//! 2. `crustd panel` shows the secret and gets a code, which works once and
//!    only for a few minutes.
//! 3. The page exchanges the code for a session.
//!
//! All of it is forgotten when the node stops.

use std::collections::BTreeMap;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use axum::body::Bytes;
use axum::http::{Request, header};
use crustline_net::{private_file, random};
use http_body_util::{BodyExt, Empty, Limited};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;

const CODE_LIFETIME: u64 = 5 * 60_000;
const SESSION_LIFETIME: u64 = 12 * 60 * 60_000;
/// Most codes and most sessions at the same time. The oldest one makes room.
const MAX_OPEN: usize = 16;
/// Letters and digits that are hard to confuse with each other.
const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
/// 60 bits, too many to guess within the lifetime of a code.
const CODE_LENGTH: usize = 12;
/// For the answer of the node to `crustd panel`.
const PATIENCE: Duration = Duration::from_secs(5);
/// The node has to ask the other panel first.
const REMOTE_PATIENCE: Duration = Duration::from_secs(20);
const MAX_ANSWER: usize = 1024;

#[derive(Serialize, Deserialize)]
pub struct Code {
    pub code: String,
}

/// To a panel on another machine.
#[derive(Serialize, Deserialize)]
pub struct Link {
    pub link: String,
}

/// Where the node of this identity keeps the way into its panel.
pub fn file_beside(identity: &Path) -> PathBuf {
    identity.with_extension("panel")
}

/// The code is in the part of the link that browsers do not send.
pub fn link(address: SocketAddr, code: &str) -> String {
    format!("http://{address}/#code={code}")
}

pub struct Access {
    secret: String,
    codes: Mutex<Tickets>,
    sessions: Mutex<Tickets>,
}

/// When each ticket expires. Only hashes are kept, so that the time a search
/// takes says nothing about the tickets.
#[derive(Default)]
struct Tickets(BTreeMap<[u8; 32], u64>);

impl Tickets {
    fn add(&mut self, ticket: &str, expires: u64, now: u64) {
        self.0.retain(|_, expires| *expires > now);
        if self.0.len() >= MAX_OPEN {
            let oldest = self.0.iter().min_by_key(|(_, expires)| **expires);
            if let Some(oldest) = oldest.map(|(hash, _)| *hash) {
                self.0.remove(&oldest);
            }
        }
        self.0.insert(hash(ticket), expires);
    }

    fn contains(&self, ticket: &str, now: u64) -> bool {
        let expires = self.0.get(&hash(ticket));
        expires.is_some_and(|expires| *expires > now)
    }

    fn take(&mut self, ticket: &str, now: u64) -> bool {
        let expires = self.0.remove(&hash(ticket));
        expires.is_some_and(|expires| expires > now)
    }
}

fn hash(ticket: &str) -> [u8; 32] {
    Sha256::digest(ticket).into()
}

fn lock(tickets: &Mutex<Tickets>) -> MutexGuard<'_, Tickets> {
    tickets.lock().unwrap_or_else(|error| error.into_inner())
}

impl Access {
    pub fn new() -> Result<Self> {
        Ok(Self {
            secret: hex::encode(random::<32>()?),
            codes: Mutex::default(),
            sessions: Mutex::default(),
        })
    }

    pub(super) fn secret(&self) -> &str {
        &self.secret
    }

    pub fn is_secret(&self, secret: &str) -> bool {
        hash(secret) == hash(&self.secret)
    }

    pub fn new_code(&self, now: u64) -> Result<String> {
        let bytes = random::<CODE_LENGTH>()?;
        let letters = bytes.map(|byte| char::from(ALPHABET[usize::from(byte % 32)]));
        let code: String = letters.iter().collect();
        lock(&self.codes).add(&code, now + CODE_LIFETIME, now);
        Ok(code)
    }

    /// Exchanges a code for a session. A code works once. People may type it
    /// in small letters and with dashes or spaces.
    pub fn redeem(&self, code: &str, now: u64) -> Result<Option<String>> {
        let code = code.chars().filter(char::is_ascii_alphanumeric);
        let code = code.collect::<String>().to_ascii_uppercase();
        if !lock(&self.codes).take(&code, now) {
            return Ok(None);
        }
        let session = hex::encode(random::<32>()?);
        lock(&self.sessions).add(&session, now + SESSION_LIFETIME, now);
        Ok(Some(session))
    }

    pub fn is_session(&self, session: &str, now: u64) -> bool {
        lock(&self.sessions).contains(session, now)
    }

    pub fn end(&self, session: &str) {
        lock(&self.sessions).take(session, 0);
    }
}

#[derive(Serialize, Deserialize)]
struct Entrance {
    address: SocketAddr,
    secret: String,
}

/// Exists while the panel can be opened.
pub(super) struct AccessFile(PathBuf);

impl AccessFile {
    pub(super) fn create(path: &Path, address: SocketAddr, secret: &str) -> Result<Self> {
        let entrance = Entrance {
            address,
            secret: secret.into(),
        };
        private_file::write(path, &serde_json::to_vec(&entrance)?)?;
        Ok(Self(path.into()))
    }
}

impl Drop for AccessFile {
    fn drop(&mut self) {
        // One that stays behind opens nothing, because its secret is gone.
        let _ = fs::remove_file(&self.0);
    }
}

/// Asks the running node for a link, with the secret from its file.
pub async fn request_link(file: &Path) -> Result<String> {
    let (address, answer) = ask(file, "/api/code", PATIENCE).await?;
    let Code { code } = serde_json::from_slice(&answer)?;
    Ok(link(address, &code))
}

/// Asks the running node for a link to the panel on another machine.
pub async fn request_remote_link(file: &Path) -> Result<String> {
    let answer = ask(file, "/api/remote-link", REMOTE_PATIENCE).await?;
    let Link { link } = serde_json::from_slice(&answer.1)?;
    Ok(link)
}

async fn ask(file: &Path, path: &str, patience: Duration) -> Result<(SocketAddr, Bytes)> {
    let entrance = fs::read(file).with_context(|| {
        format!(
            "cannot read {}; the panel opens only while crustd runs, for the same user",
            file.display()
        )
    })?;
    let Entrance { address, secret } =
        serde_json::from_slice(&entrance).context("the access file is damaged")?;
    ensure!(
        address.ip().is_loopback(),
        "the panel is not on this machine"
    );
    let answer = tokio::time::timeout(patience, post(address, path, &secret));
    let answer = answer
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("no answer in time")))
        .context("the panel does not answer; is crustd running?")?;
    Ok((address, answer))
}

/// Plain HTTP is enough, because the request does not leave the machine.
async fn post(address: SocketAddr, path: &str, secret: &str) -> Result<Bytes> {
    let stream = TcpStream::connect(address).await?;
    let (mut requests, connection) = http1::handshake(TokioIo::new(stream)).await?;
    let request = Request::post(path)
        .header(header::HOST, address.to_string())
        .header(header::AUTHORIZATION, format!("Bearer {secret}"))
        .body(Empty::<Bytes>::new())?;
    let exchange = async {
        let answer = requests.send_request(request).await?;
        let status = answer.status();
        ensure!(status.is_success(), "the panel answered {status}");
        let body = Limited::new(answer.into_body(), MAX_ANSWER).collect();
        let body = body.await.map_err(|error| anyhow::anyhow!(error))?;
        Ok(body.to_bytes())
    };
    tokio::select! {
        result = exchange => result,
        // The connection has to be driven until the answer is complete.
        Err(error) = connection => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_works_once_and_not_for_long() {
        let access = Access::new().unwrap();
        let code = access.new_code(0).unwrap();
        let session = access.redeem(&code, 1).unwrap().unwrap();
        assert_eq!(access.redeem(&code, 1).unwrap(), None);
        assert!(access.is_session(&session, 1));
        assert!(!access.is_session(&session, 1 + SESSION_LIFETIME));

        let code = access.new_code(0).unwrap();
        assert_eq!(access.redeem(&code, CODE_LIFETIME).unwrap(), None);
    }

    #[test]
    fn a_code_can_be_typed_by_hand() {
        let access = Access::new().unwrap();
        let code = access.new_code(0).unwrap().to_ascii_lowercase();
        let typed = format!(" {}-{} ", &code[..6], &code[6..]);
        assert!(access.redeem(&typed, 1).unwrap().is_some());
    }

    #[test]
    fn a_session_ends_when_the_owner_leaves() {
        let access = Access::new().unwrap();
        let code = access.new_code(0).unwrap();
        let session = access.redeem(&code, 1).unwrap().unwrap();
        access.end(&session);
        assert!(!access.is_session(&session, 1));
    }

    #[test]
    fn the_number_of_open_codes_is_limited() {
        let access = Access::new().unwrap();
        let first = access.new_code(0).unwrap();
        for now in 1..=MAX_OPEN as u64 {
            access.new_code(now).unwrap();
        }
        assert_eq!(lock(&access.codes).0.len(), MAX_OPEN);
        assert_eq!(access.redeem(&first, 20).unwrap(), None);
    }
}
