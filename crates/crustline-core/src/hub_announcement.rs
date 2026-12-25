//! What a `hub.announce` record says.
//!
//! Provisional: CRUST-4 will define it. The fields follow section 11.2 of the
//! architecture plan.

use crate::announcement::{field, text, uint};
use crate::cbor::Value;
use crate::record::Record;

pub const KIND: &str = "hub.announce";
/// How long an announcement is valid, in milliseconds.
pub const LIFETIME_MS: u64 = 24 * 3_600_000;

/// The Hub answers requests for its catalog.
pub const CATALOG: &str = "catalog";
/// Other Hubs can synchronize with it.
pub const SYNC: &str = "sync";
/// It tells the addresses of other Hubs.
pub const PEX: &str = "pex";

const HTTPS: &str = "https";

/// What a Hub says about itself. Who reads it has to connect and ask for a
/// proof before believing the address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubAnnouncement {
    pub endpoints: Vec<HubEndpoint>,
    pub capabilities: Vec<String>,
    /// The games whose servers it stores. `None` for all games, never empty.
    pub games: Option<Vec<String>>,
}

/// Where the Hub serves HTTPS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubEndpoint {
    pub host: String,
    pub port: u16,
}

impl HubAnnouncement {
    pub fn to_body(&self) -> Value {
        let endpoints = self.endpoints.iter().map(|endpoint| {
            Value::fields([
                (0, Value::text(HTTPS)),
                (1, Value::text(&endpoint.host)),
                (2, Value::Uint(endpoint.port.into())),
            ])
        });
        let texts = |items: &[String]| Value::Array(items.iter().map(Value::text).collect());
        Value::fields([
            (0, Value::Array(endpoints.collect())),
            (1, texts(&self.capabilities)),
            (2, self.games.as_deref().map_or(Value::Null, texts)),
        ])
    }

    /// Reads the announcement in a record. `None` if it is of another type,
    /// is a deletion, or needs capabilities that this version does not have.
    pub fn from_record(record: &Record) -> Option<Self> {
        if record.kind() != KIND
            || !record.tag().is_empty()
            || record.is_deletion()
            || !record.must().is_empty()
        {
            return None;
        }
        let body = record.body()?;
        let Value::Array(endpoints) = field(body, 0)? else {
            return None;
        };
        Some(Self {
            // Endpoints of a later version may be of unknown kinds.
            endpoints: endpoints.iter().filter_map(read_endpoint).collect(),
            capabilities: texts(field(body, 1)?)?,
            games: match field(body, 2)? {
                Value::Null => None,
                games => Some(texts(games).filter(|games| !games.is_empty())?),
            },
        })
    }

    pub fn has(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|known| known == capability)
    }
}

fn read_endpoint(value: &Value) -> Option<HubEndpoint> {
    if text(value, 0)? != HTTPS {
        return None;
    }
    Some(HubEndpoint {
        host: text(value, 1)?,
        port: uint(value, 2)?.try_into().ok().filter(|port| *port != 0)?,
    })
}

fn texts(value: &Value) -> Option<Vec<String>> {
    let Value::Array(items) = value else {
        return None;
    };
    let items = items.iter().map(|item| match item {
        Value::Text(text) => Some(text.clone()),
        _ => None,
    });
    items.collect()
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::SigningKey;

    use super::*;
    use crate::record::{Draft, Network, Signer, SubjectId};

    fn announcement(games: Option<Vec<String>>) -> HubAnnouncement {
        HubAnnouncement {
            endpoints: vec![HubEndpoint {
                host: "192.0.2.1".into(),
                port: 8443,
            }],
            capabilities: vec![CATALOG.into(), SYNC.into()],
            games,
        }
    }

    fn record(body: Value) -> Record {
        let draft = Draft {
            network: Network([1; 8]),
            kind: KIND.into(),
            subject: SubjectId([2; 32]),
            tag: Vec::new(),
            ts: 1_000_000,
            expires: 1_000_000 + LIFETIME_MS,
            deleted: false,
            signer: Signer::Slot {
                slot: "node".into(),
                generation: 1,
            },
            must: Vec::new(),
            body,
        };
        draft.sign(&SigningKey::from_bytes(&[3; 32])).unwrap()
    }

    #[test]
    fn survives_a_record() {
        for games in [None, Some(vec!["org.example.game".into()])] {
            let announcement = announcement(games);
            let record = record(announcement.to_body());
            assert_eq!(HubAnnouncement::from_record(&record), Some(announcement));
        }
    }

    #[test]
    fn unknown_fields_and_endpoints_are_skipped() {
        let Value::Map(mut body) = announcement(None).to_body() else {
            unreachable!();
        };
        let Value::Array(endpoints) = &mut body[0].1 else {
            unreachable!();
        };
        endpoints.push(Value::fields([(0, Value::text("new"))]));
        body.push((Value::Uint(99), Value::Null));
        let record = record(Value::Map(body));
        let read = HubAnnouncement::from_record(&record);
        assert_eq!(read, Some(announcement(None)));
    }

    /// Otherwise "no game" and "every game" could be confused.
    #[test]
    fn an_empty_list_of_games_is_refused() {
        let record = record(announcement(Some(Vec::new())).to_body());
        assert_eq!(HubAnnouncement::from_record(&record), None);
    }
}
