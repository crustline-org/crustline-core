//! What a `server.announce` record says.
//!
//! Provisional: CRUST-3 will define it. The fields follow sections 5.3 and
//! 11.2 of the architecture plan.

use crate::cbor::Value;
use crate::compat::Descriptor;
use crate::picture::PictureHash;
use crate::project::read_id;
use crate::record::{Record, SubjectId};

pub const KIND: &str = "server.announce";
/// How long an announcement is valid, in milliseconds.
pub const LIFETIME_MS: u64 = 15 * 60_000;

/// What a server says about itself. All of it is the word of the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Announcement {
    pub name: String,
    /// Identifies the game, for example `org.example.game`. It is the tag of the
    /// record, up to 64 bytes, so each game of a server has its own versions.
    pub game: String,
    pub endpoints: Vec<Endpoint>,
    pub players: u64,
    pub max_players: u64,
    /// Players who wait for a free place.
    pub queue: u64,
    /// What the game of a player has to be like.
    pub compat: Option<Descriptor>,
    pub about: About,
    /// The server that leads the project to which this one belongs. It is only
    /// a claim: see [`crate::project`].
    pub project: Option<SubjectId>,
    /// Whether the server has a [`crate::profile::JoinScreen`]. An older record
    /// of one does not count without this.
    pub has_join_screen: bool,
}

/// What people see in a list to choose a server. Longer texts belong in
/// `server.profile`, because an announcement is repeated all the time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct About {
    /// Codes such as `en`, the main one first.
    pub languages: Vec<String>,
    /// How it is played, in a word or two, such as `Roleplay`.
    pub mode: Option<String>,
    /// One short line that says what awaits the player.
    pub summary: Option<String>,
    /// For the list, see [`crate::picture`].
    pub picture: Option<PictureHash>,
}

impl About {
    /// Older versions read only the first four.
    pub const MAX_LANGUAGES: usize = 8;
    /// In characters.
    pub const MAX_MODE: usize = 24;
    /// In characters.
    pub const MAX_SUMMARY: usize = 45;

    /// Two or three small letters, as in ISO 639.
    pub fn is_language(text: &str) -> bool {
        matches!(text.len(), 2 | 3) && text.bytes().all(|c| c.is_ascii_lowercase())
    }

    /// Whether the text is one line that is not too long.
    pub fn is_summary(text: &str) -> bool {
        is_line(text, Self::MAX_SUMMARY)
    }

    pub(crate) fn fields(&self) -> impl Iterator<Item = (Value, Value)> {
        let languages = self.languages.iter().map(Value::text);
        let languages = (!self.languages.is_empty()).then(|| Value::Array(languages.collect()));
        let mode = self.mode.as_ref().map(Value::text);
        let summary = self.summary.as_ref().map(Value::text);
        let picture = self.picture.map(|hash| Value::Bytes(hash.0.into()));
        [(5, languages), (6, mode), (7, summary), (10, picture)]
            .into_iter()
            .filter_map(|(key, value)| Some((Value::Uint(key), value?)))
    }

    /// What breaks a rule is left out, because the server can still be joined.
    pub(crate) fn from_body(body: &Value) -> Self {
        let languages = match field(body, 5) {
            Some(Value::Array(items)) => items.as_slice(),
            _ => &[],
        };
        let languages = languages.iter().filter_map(|item| match item {
            Value::Text(code) if Self::is_language(code) => Some(code.clone()),
            _ => None,
        });
        Self {
            languages: languages.take(Self::MAX_LANGUAGES).collect(),
            mode: text(body, 6).filter(|mode| mode.chars().count() <= Self::MAX_MODE),
            summary: text(body, 7).filter(|summary| Self::is_summary(summary)),
            picture: field(body, 10).and_then(read_hash).map(PictureHash),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub kind: Kind,
    pub purpose: Purpose,
    pub transport: Transport,
    pub host: String,
    pub port: u16,
    /// Lower values are tried first.
    pub priority: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The machine of the server itself.
    Direct,
    /// A relay in front of it. Players connect in the same way (plan, section
    /// 5.3).
    Relay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// The Crustline node beside the game server.
    Node,
    Game,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Udp,
    Tcp,
    Quic,
}

impl Announcement {
    /// The body of the record. The game belongs in the tag.
    pub fn to_body(&self) -> Value {
        let endpoints = self.endpoints.iter().map(Endpoint::to_value).collect();
        let mut fields = vec![
            (Value::Uint(0), Value::text(&self.name)),
            (Value::Uint(1), Value::Array(endpoints)),
            (Value::Uint(2), Value::Uint(self.players)),
            (Value::Uint(3), Value::Uint(self.max_players)),
        ];
        let compat = self.compat.as_ref().map(Descriptor::to_value);
        fields.extend(compat.map(|compat| (Value::Uint(4), compat)));
        fields.extend(self.about.fields());
        // Most servers have no queue, and the record is sent all the time.
        if self.queue > 0 {
            fields.push((Value::Uint(8), Value::Uint(self.queue)));
        }
        let project = self.project.map(|id| Value::Bytes(id.0.into()));
        fields.extend(project.map(|id| (Value::Uint(9), id)));
        if self.has_join_screen {
            fields.push((Value::Uint(11), Value::Bool(true)));
        }
        // The keys of `About` lie on both sides of those above.
        fields.sort_by_key(|(key, _)| match key {
            Value::Uint(key) => *key,
            _ => u64::MAX,
        });
        Value::Map(fields)
    }

    /// Reads the announcement in a record. `None` if it is of another type,
    /// is a deletion, or needs capabilities that this version does not have.
    pub fn from_record(record: &Record) -> Option<Self> {
        if record.kind() != KIND || record.is_deletion() || !record.must().is_empty() {
            return None;
        }
        let body = record.body()?;
        Some(Self {
            name: text(body, 0)?,
            game: String::from_utf8(record.tag().to_vec()).ok()?,
            endpoints: match field(body, 1)? {
                // Endpoints of a later version may be of unknown kinds.
                Value::Array(items) => items.iter().filter_map(Endpoint::from_value).collect(),
                _ => return None,
            },
            players: uint(body, 2)?,
            max_players: uint(body, 3)?,
            queue: uint(body, 8).unwrap_or(0),
            compat: field(body, 4).map(Descriptor::from_value),
            about: About::from_body(body),
            project: field(body, 9).and_then(read_id),
            has_join_screen: field(body, 11) == Some(&Value::Bool(true)),
        })
    }
}

impl Endpoint {
    fn to_value(&self) -> Value {
        let transport = match self.transport {
            Transport::Udp => "udp",
            Transport::Tcp => "tcp",
            Transport::Quic => "quic",
        };
        let purpose = match self.purpose {
            Purpose::Node => "node",
            Purpose::Game => "game",
        };
        let kind = match self.kind {
            Kind::Direct => "direct",
            Kind::Relay => "relay",
        };
        Value::fields([
            (0, Value::text(kind)),
            (1, Value::text(transport)),
            (2, Value::text(&self.host)),
            (3, Value::Uint(self.port.into())),
            (5, Value::text(purpose)),
            (6, Value::Uint(self.priority)),
        ])
    }

    fn from_value(value: &Value) -> Option<Self> {
        Some(Self {
            kind: match text(value, 0)?.as_str() {
                "direct" => Kind::Direct,
                "relay" => Kind::Relay,
                _ => return None,
            },
            transport: match text(value, 1)?.as_str() {
                "udp" => Transport::Udp,
                "tcp" => Transport::Tcp,
                "quic" => Transport::Quic,
                _ => return None,
            },
            host: text(value, 2)?,
            port: uint(value, 3)?.try_into().ok().filter(|port| *port != 0)?,
            purpose: match text(value, 5)?.as_str() {
                "node" => Purpose::Node,
                "game" => Purpose::Game,
                _ => return None,
            },
            priority: uint(value, 6)?,
        })
    }
}

pub(crate) fn field(map: &Value, key: u64) -> Option<&Value> {
    let Value::Map(entries) = map else {
        return None;
    };
    let entry = entries.iter().find(|(found, _)| *found == Value::Uint(key));
    entry.map(|(_, value)| value)
}

/// Whether the text is one line of up to `limit` characters.
pub(crate) fn is_line(text: &str, limit: usize) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= limit
        && !text.contains(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

pub(crate) fn read_hash(value: &Value) -> Option<[u8; 32]> {
    match value {
        Value::Bytes(hash) => hash.as_slice().try_into().ok(),
        _ => None,
    }
}

pub(crate) fn text(map: &Value, key: u64) -> Option<String> {
    match field(map, key)? {
        Value::Text(text) => Some(text.clone()),
        _ => None,
    }
}

pub(crate) fn uint(map: &Value, key: u64) -> Option<u64> {
    match field(map, key)? {
        Value::Uint(number) => Some(*number),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::SigningKey;

    use super::*;
    use crate::record::{Draft, Network, Signer};

    fn announcement() -> Announcement {
        Announcement {
            name: "A server".into(),
            game: "org.example.game".into(),
            endpoints: vec![Endpoint {
                kind: Kind::Relay,
                purpose: Purpose::Node,
                transport: Transport::Tcp,
                host: "192.0.2.1".into(),
                port: 443,
                priority: 0,
            }],
            players: 3,
            max_players: 16,
            queue: 2,
            compat: Some(Descriptor {
                engine: Some("engine".into()),
                ..Descriptor::default()
            }),
            about: About {
                languages: vec!["en".into(), "de".into()],
                mode: Some("Roleplay".into()),
                summary: Some("A town by the sea".into()),
                picture: Some(PictureHash([5; 32])),
            },
            project: Some(SubjectId([4; 32])),
            has_join_screen: true,
        }
    }

    fn record(body: Value, must: &[&str]) -> Record {
        let draft = Draft {
            network: Network([1; 8]),
            kind: KIND.into(),
            subject: SubjectId([2; 32]),
            tag: b"org.example.game".to_vec(),
            ts: 1_000_000,
            expires: 1_000_000 + LIFETIME_MS,
            deleted: false,
            signer: Signer::Slot {
                slot: "node".into(),
                generation: 1,
            },
            must: must.iter().map(|must| must.to_string()).collect(),
            body,
        };
        draft.sign(&SigningKey::from_bytes(&[3; 32])).unwrap()
    }

    #[test]
    fn survives_a_record() {
        let record = record(announcement().to_body(), &[]);
        assert_eq!(Announcement::from_record(&record), Some(announcement()));
    }

    #[test]
    fn unknown_fields_and_endpoints_are_skipped() {
        let Value::Map(mut body) = announcement().to_body() else {
            unreachable!();
        };
        let Value::Array(endpoints) = &mut body[1].1 else {
            unreachable!();
        };
        endpoints.push(Value::Map(vec![(Value::Uint(0), Value::text("new"))]));
        body.push((Value::Uint(99), Value::Null));
        let record = record(Value::Map(body), &[]);
        assert_eq!(Announcement::from_record(&record), Some(announcement()));
    }

    #[test]
    fn a_wrong_text_or_language_does_not_hide_the_server() {
        let mut wrong = announcement();
        wrong.about = About {
            languages: vec!["EN".into(), "../x".into(), "pl".into()],
            mode: Some("x".repeat(About::MAX_MODE + 1)),
            summary: Some("two\nlines".into()),
            picture: None,
        };
        let read = Announcement::from_record(&record(wrong.to_body(), &[])).unwrap();
        assert_eq!(read.name, wrong.name);
        assert_eq!(read.about.languages, ["pl"]);
        assert_eq!(read.about.mode, None);
        assert_eq!(read.about.summary, None);
    }

    #[test]
    fn a_summary_is_one_short_line() {
        assert!(About::is_summary(&"я".repeat(About::MAX_SUMMARY)));
        for wrong in ["", "  ", "a\nb", "a\u{2028}b", &"x".repeat(46)] {
            assert!(!About::is_summary(wrong), "{wrong:?}");
        }
    }

    #[test]
    fn without_a_queue_nothing_is_said_about_it() {
        let mut free = announcement();
        free.queue = 0;
        let body = free.to_body();
        assert_eq!(field(&body, 8), None);
        assert_eq!(Announcement::from_record(&record(body, &[])), Some(free));
    }

    #[test]
    fn a_body_that_needs_more_is_not_interpreted() {
        let demanding = record(announcement().to_body(), &["new"]);
        assert_eq!(Announcement::from_record(&demanding), None);
        let empty = record(Value::Map(Vec::new()), &[]);
        assert_eq!(Announcement::from_record(&empty), None);
    }
}
