//! Servers that run no node, as the official lists of their multiplayers name them.
//!
//! Nothing here is signed: it is what those lists say. So a launcher takes it only from
//! a Hub that it has been told to trust, shows these servers apart from the others, and
//! lets the player enter without a sign-in.

use std::net::{Ipv6Addr, SocketAddrV4};

use anyhow::{Context, Result, ensure};
use crustline_core::record::SubjectId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Comes before what is hashed, so that the number of such a server is never the
/// ServerID of a real one.
const PURPOSE: &str = "opentrack outside server v1\n";
/// Programs read no longer answers of a Hub.
pub const MAX_FILE: usize = 256 * 1024;
/// More do not fit into [`MAX_FILE`].
pub const MAX_SERVERS: usize = 500;
/// In characters.
pub const MAX_NAME: usize = 64;
/// No game has more places.
pub const MAX_PLACES: u64 = 10_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    /// Identifier of the game, such as `org.example.game`.
    pub game: String,
    /// Where the game goes, such as `192.0.2.1:30120`.
    pub address: String,
    /// SHA-256 of the certificate, for a game that checks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    pub name: String,
    pub players: u64,
    pub max_players: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct List {
    pub servers: Vec<Server>,
}

impl Server {
    /// Takes the place of a ServerID wherever the player or the owner of a launcher
    /// chooses a server. It is the same for everybody.
    pub fn id(&self) -> SubjectId {
        let text = format!("{PURPOSE}{}\n{}", self.game, self.address);
        SubjectId(Sha256::digest(text).into())
    }

    /// A stranger wrote all of it, and the address goes into the orders for a game.
    fn is_sound(&self) -> bool {
        let is_fingerprint = |text: &String| {
            text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        is_address(&self.address)
            && self.fingerprint.as_ref().is_none_or(is_fingerprint)
            && !self.name.is_empty()
            && self.name.chars().count() <= MAX_NAME
            && self.players <= self.max_players
            && self.max_players <= MAX_PLACES
    }
}

impl List {
    /// Leaves out what cannot be used, and the emptiest servers if there are too many.
    pub fn new(mut servers: Vec<Server>) -> Self {
        servers.retain(Server::is_sound);
        servers.sort_by(|a, b| {
            let place = |server: &Server| (server.game.clone(), server.address.clone());
            b.players
                .cmp(&a.players)
                .then_with(|| place(a).cmp(&place(b)))
        });
        servers.truncate(MAX_SERVERS);
        Self { servers }
    }

    pub fn read(file: &[u8]) -> Result<Self> {
        ensure!(file.len() <= MAX_FILE, "the list is too large");
        let list: Self = serde_json::from_slice(file).context("this is not a list of servers")?;
        Ok(Self::new(list.servers))
    }

    pub fn write(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("texts and numbers can be written")
    }
}

/// `192.0.2.1:1`, `[2001:db8::1]:1` or `play.example.org:1`, each in its only spelling.
fn is_address(text: &str) -> bool {
    if let Ok(address) = text.parse::<SocketAddrV4>() {
        return address.port() != 0 && address.to_string() == text;
    }
    let Some((host, port)) = text.rsplit_once(':') else {
        return false;
    };
    if !port
        .parse::<u16>()
        .is_ok_and(|number| number != 0 && number.to_string() == port)
    {
        return false;
    }
    if let Some(inner) = host.strip_prefix('[') {
        let inner = inner.strip_suffix(']').unwrap_or_default();
        return inner
            .parse::<Ipv6Addr>()
            .is_ok_and(|ip| ip.to_string() == inner);
    }
    let labels: Vec<_> = host.split('.').collect();
    let is_label = |label: &&str| {
        (1..=63).contains(&label.len())
            && label
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
            && !label.starts_with('-')
            && !label.ends_with('-')
    };
    // The last part of a name has letters, and that of an address in digits has none.
    let is_name = |label: &&str| label.starts_with(|first: char| first.is_ascii_lowercase());
    host.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(is_label)
        && labels.last().is_some_and(is_name)
}

/// A name for one line: without characters that nobody sees or that turn it around.
pub fn plain_name(text: &str) -> String {
    let is_hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    let text: String = text.chars().filter(|c| !is_hidden(*c)).collect();
    let text: String = text.trim().chars().take(MAX_NAME).collect();
    text.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(address: &str, players: u64) -> Server {
        Server {
            game: "org.example.game".into(),
            address: address.into(),
            fingerprint: None,
            name: "Harbor".into(),
            players,
            max_players: 100,
        }
    }

    #[test]
    fn the_number_is_the_same_everywhere() {
        // The launcher has this test with the same number.
        assert_eq!(
            hex::encode(server("192.0.2.1:30120", 1).id().0),
            "217d8618e4efa7c81b3e393ca7915e8e0c15a45a6e800b2aef7979a55d71b95c"
        );
        let id = |address| server(address, 1).id();
        assert_ne!(id("192.0.2.1:30120"), id("192.0.2.1:30121"));
    }

    #[test]
    fn only_addresses_in_their_usual_spelling_count() {
        for good in [
            "192.0.2.1:1",
            "[2001:db8::1]:30120",
            "play.a-b.example:65535",
        ] {
            assert!(is_address(good), "{good}");
        }
        for bad in [
            "",
            "192.0.2.1",
            "192.0.2.1:0",
            "192.0.2.1:+5",
            "192.0.2.01:1",
            "192.0.2:1",
            "localhost:1",
            "Play.example:1",
            "a b.example:1",
            "a.example\n:1",
            "-a.example:1",
            "a..example:1",
            "2001:db8::1:1",
            "[2001:DB8::1]:1",
            "a.example:65536",
        ] {
            assert!(!is_address(bad), "{bad}");
        }
    }

    #[test]
    fn a_list_survives_and_loses_what_is_wrong() {
        let mut wrong = server("192.0.2.3:1", 5);
        wrong.fingerprint = Some("07 disconnect".into());
        let mut full = server("192.0.2.4:1", 5);
        full.players = 101;
        let list = List::new(vec![
            server("192.0.2.1:1", 1),
            wrong,
            full,
            server("192.0.2.2:1", 2),
        ]);
        let addresses: Vec<_> = list.servers.iter().map(|it| it.address.as_str()).collect();
        assert_eq!(addresses, ["192.0.2.2:1", "192.0.2.1:1"]);
        assert_eq!(List::read(&list.write()).unwrap(), list);
        assert!(List::read(b"[]").is_err());
    }

    #[test]
    fn the_longest_list_can_be_read() {
        let servers = (0..MAX_SERVERS as u16 + 9).map(|port| Server {
            fingerprint: Some("0".repeat(64)),
            name: "я".repeat(MAX_NAME),
            ..server(
                &format!("{}.example.org:{}", "a".repeat(40), 10_000 + port),
                1,
            )
        });
        let file = List::new(servers.collect()).write();
        assert!(file.len() <= MAX_FILE, "{}", file.len());
        assert_eq!(List::read(&file).unwrap().servers.len(), MAX_SERVERS);
    }

    #[test]
    fn a_name_has_nothing_hidden() {
        assert_eq!(plain_name(" a\u{202e}b\n\u{200b} "), "ab");
        assert_eq!(plain_name(&"x".repeat(99)).len(), MAX_NAME);
    }
}
