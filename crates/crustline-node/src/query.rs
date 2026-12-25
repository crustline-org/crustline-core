//! Asks a game server for its status over the SA-MP query protocol, which
//! open.mp servers also answer. Nothing has to be installed in the game.
//!
//! The protocol is described at <https://open.mp/docs/tutorials/QueryMechanism>.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use anyhow::{Context, Result};
use encoding_rs::Encoding;
use tokio::net::{UdpSocket, lookup_host};
use tokio::sync::watch;
use tokio::time::{Instant, timeout};

use crate::status::Status;

/// The four letters, the address, the port and the kind of the question.
const HEADER: usize = 11;
/// Larger than any answer about the server.
const MAX_ANSWER: usize = 2048;
/// Longest name in characters. The game itself allows fewer.
const MAX_NAME: usize = 128;

/// How to ask the game.
pub struct Query {
    pub host: String,
    pub port: u16,
    /// Replaces the name that the game gives.
    pub name: Option<String>,
    /// For names that are not UTF-8. The protocol does not tell the encoding.
    pub encoding: &'static Encoding,
    pub timing: Timing,
}

pub struct Timing {
    /// Between two questions.
    pub interval: Duration,
    /// For an answer.
    pub timeout: Duration,
    /// Without any answer, until the game counts as stopped. Longer than a
    /// change of the game mode takes.
    pub patience: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(10),
            timeout: Duration::from_secs(2),
            patience: Duration::from_secs(60),
        }
    }
}

impl Query {
    /// Keeps the status up to date for as long as somebody reads it.
    pub async fn run(&self, status: watch::Sender<Option<Status>>) {
        let mut ticks = tokio::time::interval(self.timing.interval);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut answered = Instant::now();
        let mut is_silent = false;
        loop {
            tokio::select! {
                _ = ticks.tick() => {}
                () = status.closed() => return,
            }
            match self.ask().await {
                Ok(new) => {
                    if status.borrow().is_none() {
                        println!("the game answers: {}", new.name.escape_debug());
                    }
                    answered = Instant::now();
                    is_silent = false;
                    let new = Some(new);
                    status.send_if_modified(|old| {
                        let is_changed = *old != new;
                        *old = new;
                        is_changed
                    });
                }
                Err(error) => {
                    if !is_silent {
                        eprintln!("the game at {}:{}: {error:#}", self.host, self.port);
                    }
                    is_silent = true;
                    if answered.elapsed() >= self.timing.patience && status.borrow().is_some() {
                        eprintln!("the game has stopped answering");
                        status.send_replace(None);
                    }
                }
            }
        }
    }

    /// Asks once.
    pub async fn ask(&self) -> Result<Status> {
        let answer = timeout(self.timing.timeout, self.exchange());
        let answer = answer.await.context("no answer")??;
        let mut status = parse(&answer, self.encoding).context("the answer is malformed")?;
        if let Some(name) = &self.name {
            status.name.clone_from(name);
        }
        Ok(status)
    }

    async fn exchange(&self) -> Result<Vec<u8>> {
        let mut addresses = lookup_host((self.host.as_str(), self.port)).await?;
        let address = addresses.find_map(|address| match address {
            SocketAddr::V4(address) => Some(address),
            SocketAddr::V6(_) => None,
        });
        let address = address.context("the host has no IPv4 address")?;
        // A new socket each time, so that a late answer is never taken for the
        // next one. Connected, so that only the game can answer.
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
        socket.connect(address).await?;
        let question = question(address);
        socket.send(&question).await?;
        let mut answer = vec![0; MAX_ANSWER];
        loop {
            let length = socket.recv(&mut answer).await?;
            if answer[..length].starts_with(&question) {
                answer.truncate(length);
                return Ok(answer);
            }
        }
    }
}

fn question(address: SocketAddrV4) -> [u8; HEADER] {
    let mut question = *b"SAMP......i";
    question[4..8].copy_from_slice(&address.ip().octets());
    question[8..10].copy_from_slice(&address.port().to_le_bytes());
    question
}

/// The answer goes on with the game mode and the language, which are not used.
fn parse(answer: &[u8], encoding: &'static Encoding) -> Option<Status> {
    let (_is_locked, rest) = answer.get(HEADER..)?.split_first()?;
    let (players, rest) = rest.split_first_chunk()?;
    let (max_players, rest) = rest.split_first_chunk()?;
    let (length, rest) = rest.split_first_chunk()?;
    let name = rest.get(..u32::from_le_bytes(*length).try_into().ok()?)?;
    Some(Status {
        name: decode(name, encoding),
        players: u16::from_le_bytes(*players).into(),
        max_players: u16::from_le_bytes(*max_players).into(),
        ..Status::default()
    })
}

fn decode(name: &[u8], encoding: &'static Encoding) -> String {
    let name = match std::str::from_utf8(name) {
        Ok(name) => name.into(),
        Err(_) => encoding.decode_without_bom_handling(name).0,
    };
    let name: String = name.chars().filter(|char| !char.is_control()).collect();
    name.trim().chars().take(MAX_NAME).collect()
}

#[cfg(test)]
mod tests {
    use encoding_rs::{WINDOWS_1251, WINDOWS_1252};

    use super::*;

    /// An answer from an open.mp server, with the game mode and the language.
    const ANSWER: &[u8] =
        b"SAMP\x7f\0\0\x01\x61\x1ei\0\x03\0\x32\0\x0e\0\0\0open.mp server\x04\0\0\0Test\x02\0\0\0EN";

    #[test]
    fn a_question_names_the_address_and_the_port() {
        let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 7777);
        assert_eq!(question(address), ANSWER[..HEADER]);
    }

    #[test]
    fn an_answer_is_read() {
        let status = parse(ANSWER, WINDOWS_1252).unwrap();
        assert_eq!(status.name, "open.mp server");
        assert_eq!((status.players, status.max_players), (3, 50));
    }

    #[test]
    fn an_answer_that_is_cut_off_is_refused() {
        let end_of_name = HEADER + 9 + 14;
        for length in 0..end_of_name {
            assert_eq!(parse(&ANSWER[..length], WINDOWS_1252), None);
        }
    }

    #[test]
    fn a_name_can_be_in_an_old_encoding() {
        assert_eq!(decode(b"\xcc\xee\xf1\xea\xe2\xe0", WINDOWS_1251), "Москва");
        assert_eq!(decode("Москва".as_bytes(), WINDOWS_1251), "Москва");
        assert_eq!(decode(b"S\xe3o Paulo", WINDOWS_1252), "São Paulo");
    }

    #[test]
    fn a_name_is_one_line_of_limited_length() {
        assert_eq!(decode(b" My\x1b\nserver \0", WINDOWS_1252), "Myserver");
        assert_eq!(decode(&[b'a'; 1000], WINDOWS_1252).len(), MAX_NAME);
    }
}
