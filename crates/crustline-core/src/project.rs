//! What a `project.profile` record says: several servers that belong together.
//!
//! Provisional, like the announcement. One of the servers leads the project
//! and signs the record with its own identity, so a project needs no other key.
//! A server belongs to a project only if both say so: the record names the
//! server, and the announcement of the server names the project. Nobody can add
//! somebody else's server to a project, or a server to somebody else's.

use crate::announcement::{About, field, read_hash, text};
use crate::cbor::Value;
use crate::record::{Record, SubjectId};

pub const KIND: &str = "project.profile";
/// How long the record is valid, in milliseconds. The project stays together
/// for this long after the server that leads it was last there.
pub const LIFETIME_MS: u64 = 30 * 24 * 3_600_000;

/// What a project says about itself. The tag of the record is the game, as in
/// an announcement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub name: String,
    pub game: String,
    /// All servers, also the one that leads the project.
    pub servers: Vec<SubjectId>,
    pub about: About,
}

impl Project {
    /// Keeps the record within its size.
    pub const MAX_SERVERS: usize = 200;

    pub fn includes(&self, server: SubjectId) -> bool {
        self.servers.contains(&server)
    }

    /// The body of the record. The game belongs in the tag.
    pub fn to_body(&self) -> Value {
        let servers = self.servers.iter().map(|id| Value::Bytes(id.0.into()));
        let mut fields = vec![
            (Value::Uint(0), Value::text(&self.name)),
            (Value::Uint(1), Value::Array(servers.collect())),
        ];
        fields.extend(self.about.fields());
        Value::Map(fields)
    }

    /// Reads the project in a record. `None` if it is of another type, is a
    /// deletion, or needs capabilities that this version does not have.
    pub fn from_record(record: &Record) -> Option<Self> {
        if record.kind() != KIND || record.is_deletion() || !record.must().is_empty() {
            return None;
        }
        let body = record.body()?;
        let Value::Array(servers) = field(body, 1)? else {
            return None;
        };
        Some(Self {
            name: text(body, 0)?,
            game: String::from_utf8(record.tag().to_vec()).ok()?,
            servers: servers
                .iter()
                .take(Self::MAX_SERVERS)
                .filter_map(read_id)
                .collect(),
            about: About::from_body(body),
        })
    }
}

pub(crate) fn read_id(value: &Value) -> Option<SubjectId> {
    read_hash(value).map(SubjectId)
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::SigningKey;

    use super::*;
    use crate::picture::PictureHash;
    use crate::record::{Draft, Network, Signer};

    fn project(servers: usize) -> Project {
        let id = |index: usize| SubjectId([index as u8; 32]);
        Project {
            name: "П".repeat(128),
            game: "x".repeat(64),
            servers: (0..servers).map(id).collect(),
            about: About {
                languages: vec!["eng".into(); About::MAX_LANGUAGES],
                mode: Some("М".repeat(About::MAX_MODE)),
                summary: Some("Г".repeat(About::MAX_SUMMARY)),
                picture: Some(PictureHash([5; 32])),
            },
        }
    }

    fn record(project: &Project, kind: &str) -> Record {
        let draft = Draft {
            network: Network([1; 8]),
            kind: kind.into(),
            subject: SubjectId([2; 32]),
            tag: project.game.clone().into(),
            ts: 1_000_000,
            expires: 1_000_000 + LIFETIME_MS,
            deleted: false,
            signer: Signer::Slot {
                slot: "node".into(),
                generation: 1,
            },
            must: Vec::new(),
            body: project.to_body(),
        };
        draft.sign(&SigningKey::from_bytes(&[3; 32])).unwrap()
    }

    #[test]
    fn the_largest_project_fits_in_a_record() {
        let largest = project(Project::MAX_SERVERS);
        let read = Project::from_record(&record(&largest, KIND));
        assert_eq!(read, Some(largest));
    }

    #[test]
    fn more_servers_than_allowed_are_not_read() {
        let read = Project::from_record(&record(&project(Project::MAX_SERVERS + 1), KIND));
        assert_eq!(read.unwrap().servers.len(), Project::MAX_SERVERS);
    }

    #[test]
    fn a_record_of_another_type_is_not_a_project() {
        assert_eq!(Project::from_record(&record(&project(1), "other")), None);
    }
}
