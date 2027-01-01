//! Reads the official lists of multiplayers, and offers their servers that run no node.
//!
//! One Hub asks for all players, so the lists are not asked by each launcher, and the
//! players are not seen there. `crustline-outside` describes what becomes of them.

use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use axum::Router;
use axum::extract::State;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::get;
use crustline_net::outgoing::is_public;
use crustline_outside::{List, MAX_PLACES, Server, plain_name};
use reqwest::{Client, Url, redirect};
use serde::Deserialize;
use serde_json::Value;

const INTERVAL: Duration = Duration::from_secs(60);
const PATIENCE: Duration = Duration::from_secs(20);
/// How long the last answer counts while a list does not answer.
const KEPT: Duration = Duration::from_secs(10 * 60);
/// Some lists have a picture for each server in them.
const MAX_ANSWER: usize = 16 * 1024 * 1024;

/// Which list, by the game of its servers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    FasterMp,
    ViMp,
}

/// The list of a multiplayer: `app.vimp=https://masterlist.example/servers`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    kind: Kind,
    url: Url,
}

impl FromStr for Source {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        let (game, url) = text.split_once('=').context("expected GAME=ADDRESS")?;
        let kind = match game {
            "app.fastermp" => Kind::FasterMp,
            "app.vimp" => Kind::ViMp,
            _ => anyhow::bail!("only the lists of app.fastermp and app.vimp can be read"),
        };
        let url: Url = url.parse()?;
        let is_local = matches!(url.host_str(), Some("127.0.0.1" | "localhost"));
        ensure!(
            url.scheme() == "https" || (url.scheme() == "http" && is_local),
            "expected an address that starts with https://"
        );
        Ok(Self { kind, url })
    }
}

impl Kind {
    fn game(self) -> &'static str {
        match self {
            Self::FasterMp => "app.fastermp",
            Self::ViMp => "app.vimp",
        }
    }

    /// The servers on which somebody plays. What cannot be read is left out.
    fn read(self, body: &[u8]) -> Result<Vec<Server>> {
        #[derive(Deserialize)]
        struct Answer {
            servers: Vec<Value>,
        }
        let answer: Answer = serde_json::from_slice(body).context("this is not such a list")?;
        let servers = answer.servers.into_iter().filter_map(|server| match self {
            Self::FasterMp => FasterMp::deserialize(server).ok()?.server(),
            Self::ViMp => ViMp::deserialize(server).ok()?.server(),
        });
        Ok(servers.filter(|server| server.players > 0).collect())
    }

    fn server(
        self,
        address: String,
        fingerprint: Option<String>,
        name: &str,
        players: u64,
        max_players: u64,
    ) -> Server {
        let max_players = max_players.min(MAX_PLACES);
        Server {
            game: self.game().into(),
            address,
            fingerprint,
            name: plain_name(name),
            players: players.min(max_players),
            max_players,
        }
    }
}

#[derive(Deserialize)]
struct FasterMp {
    name: String,
    /// Where the game goes. `address` can be missing.
    join: String,
    fingerprint: String,
    /// The names of the players, which go nowhere from here.
    #[serde(default)]
    players: Vec<Value>,
    /// Counts instead, if it is there.
    player_count: Option<u64>,
    max_players: u64,
    /// The owner does not want the address to be shown.
    hide_address: Option<bool>,
}

impl FasterMp {
    fn server(self) -> Option<Server> {
        if self.hide_address == Some(true) {
            return None;
        }
        let address = self.join.to_ascii_lowercase();
        let address = match address.parse::<SocketAddr>() {
            Ok(address) => public(address)?,
            // A name, which the game looks up.
            Err(_) => address,
        };
        let players = self.player_count.unwrap_or(self.players.len() as u64);
        Some(Kind::FasterMp.server(
            address,
            Some(self.fingerprint.to_ascii_lowercase()),
            &self.name,
            players,
            self.max_players,
        ))
    }
}

#[derive(Deserialize)]
struct ViMp {
    name: String,
    ip: IpAddr,
    port: u16,
    players: u64,
    max_players: u64,
    /// Needs a password, for which nobody asks the player.
    #[serde(default)]
    locked: bool,
}

impl ViMp {
    fn server(self) -> Option<Server> {
        if self.locked {
            return None;
        }
        let address = public((self.ip, self.port).into())?;
        Some(Kind::ViMp.server(address, None, &self.name, self.players, self.max_players))
    }
}

/// A list must not lead players into their own network.
fn public(address: SocketAddr) -> Option<String> {
    is_public(address.ip()).then(|| address.to_string())
}

/// The last answer of one list, and when it came.
type Answer = Option<(Instant, Vec<Server>)>;

pub struct Outside {
    client: Client,
    sources: Vec<Source>,
    /// One for each source.
    answers: Mutex<Vec<Answer>>,
}

impl Outside {
    pub fn new(sources: Vec<Source>) -> Result<Self> {
        let client = Client::builder()
            .user_agent("crustline-hub")
            .timeout(PATIENCE)
            .redirect(redirect::Policy::none());
        Ok(Self {
            client: client.build()?,
            answers: Mutex::new(vec![None; sources.len()]),
            sources,
        })
    }

    pub async fn run(&self) {
        let mut interval = tokio::time::interval(INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            self.ask().await;
        }
    }

    /// Asks all lists once.
    pub async fn ask(&self) {
        for (place, source) in self.sources.iter().enumerate() {
            match self.fetch(source).await {
                Ok(servers) => self.answers()[place] = Some((Instant::now(), servers)),
                Err(error) => {
                    let game = source.kind.game();
                    eprintln!("the list of {game} cannot be read: {error:#}");
                }
            }
        }
    }

    async fn fetch(&self, source: &Source) -> Result<Vec<Server>> {
        let mut answer = self.client.get(source.url.clone()).send().await?;
        let status = answer.status();
        ensure!(status.is_success(), "the answer is {status}");
        let mut body = Vec::new();
        while let Some(chunk) = answer.chunk().await? {
            ensure!(
                body.len() + chunk.len() <= MAX_ANSWER,
                "the answer is too large"
            );
            body.extend_from_slice(&chunk);
        }
        source.kind.read(&body)
    }

    fn answers(&self) -> std::sync::MutexGuard<'_, Vec<Answer>> {
        self.answers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn list(&self, now: Instant) -> List {
        let answers = self.answers();
        let fresh = answers.iter().flatten();
        let fresh = fresh.filter(|(at, _)| now.saturating_duration_since(*at) < KEPT);
        List::new(fresh.flat_map(|(_, servers)| servers.clone()).collect())
    }
}

pub fn router(outside: Arc<Outside>) -> Router {
    Router::new()
        .route("/crustline/v1/outside", get(list))
        .with_state(outside)
}

async fn list(State(outside): State<Arc<Outside>>) -> impl IntoResponse {
    let headers = [
        (header::CONTENT_TYPE, "application/json"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::CACHE_CONTROL, "public, max-age=30"),
    ];
    (headers, outside.list(Instant::now()).write())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn read(kind: Kind, servers: Value) -> Vec<Server> {
        let body = json!({ "servers": servers, "online": 3 }).to_string();
        kind.read(body.as_bytes()).unwrap()
    }

    #[test]
    fn a_list_of_fastermp_is_read() {
        let server = |join: &str, more: Value| {
            let mut server = json!({
                "name": "Harbor", "join": join, "fingerprint": "AB".repeat(32),
                "address": null, "port": 1, "players": ["Anna", "Ben"], "max_players": 50,
                "tags": ["build-any"], "icon": "data:",
            });
            let more = more.as_object().unwrap().clone();
            server.as_object_mut().unwrap().extend(more);
            server
        };
        let servers = read(
            Kind::FasterMp,
            json!([
                server("8.8.8.8:30120", json!({})),
                server("Play.Example.org:1", json!({ "player_count": 70 })),
                server("8.8.8.9:1", json!({ "hide_address": true })),
                server("192.168.0.1:1", json!({})),
                server("8.8.8.10:1", json!({ "players": [] })),
                { "name": "damaged" },
            ]),
        );
        let shown: Vec<_> = servers
            .iter()
            .map(|it| (&*it.address, it.players))
            .collect();
        assert_eq!(shown, [("8.8.8.8:30120", 2), ("play.example.org:1", 50)]);
        assert_eq!(servers[0].fingerprint, Some("ab".repeat(32)));
        let file = String::from_utf8(List::new(servers).write()).unwrap();
        assert!(!file.contains("Anna"));
    }

    #[test]
    fn a_list_of_vimp_is_read() {
        let server = |ip: &str, players: u64, locked: bool| {
            json!({
                "name": "Harbor\u{202e}", "ip": ip, "port": 7788, "players": players,
                "max_players": 32, "locked": locked, "version": "0.4.0",
            })
        };
        let servers = read(
            Kind::ViMp,
            json!([
                server("8.8.8.8", 3, false),
                server("8.8.8.9", 3, true),
                server("8.8.8.10", 0, false),
                server("127.0.0.1", 3, false),
                server("play.example.org", 3, false),
            ]),
        );
        let [server] = &servers[..] else {
            panic!("{servers:?}")
        };
        assert_eq!(
            (&*server.address, &*server.name),
            ("8.8.8.8:7788", "Harbor")
        );
        assert_eq!((&*server.game, &server.fingerprint), ("app.vimp", &None));
    }

    #[test]
    fn a_source_names_a_known_list() {
        assert!(
            "app.vimp=https://example.org/servers"
                .parse::<Source>()
                .is_ok()
        );
        for wrong in [
            "https://example.org",
            "org.example.game=https://example.org",
            "app.vimp=http://example.org",
            "app.vimp=file:///etc/passwd",
        ] {
            assert!(wrong.parse::<Source>().is_err(), "{wrong}");
        }
    }

    #[tokio::test]
    async fn the_last_answer_stays_for_a_while() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let body = json!({ "servers": [{
            "name": "Harbor", "ip": "8.8.8.8", "port": 1, "players": 1, "max_players": 2,
        }]});
        let app = Router::new().route("/", get(move || async move { body.to_string() }));
        let site = tokio::spawn(async move { axum::serve(listener, app).await });
        let source = format!("app.vimp=http://{address}/").parse().unwrap();
        let outside = Outside::new(vec![source]).unwrap();
        outside.ask().await;
        site.abort();
        let _ = site.await;
        outside.ask().await;
        let now = Instant::now();
        assert_eq!(outside.list(now).servers.len(), 1);
        assert!(outside.list(now + KEPT).servers.is_empty());
    }
}
