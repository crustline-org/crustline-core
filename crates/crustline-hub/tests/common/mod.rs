//! A game server that signs records for the tests.

#![allow(dead_code)] // Not every test file uses every helper.

use crustline_core::announcement::{About, Announcement};
use crustline_core::cbor::Value;
use crustline_core::identity::{NewDelegation, RootKeys};
use crustline_core::phrase::Entropy;
use crustline_core::picture::{Picture, Size};
use crustline_core::record::{Draft, Network, Record, Signer, SubjectId};
use crustline_core::signature::PublicKey;
use ed25519_dalek::SigningKey;

pub const NET: Network = Network(*b"crustdev");
pub const NOW: u64 = 1_800_000_000_000;
pub const GEN: u64 = NOW / 1000 - 3600;
pub const MINUTE: u64 = 60_000;
pub const DAY: u64 = 86_400_000;

pub struct Server {
    root: RootKeys,
    pub key: SigningKey,
    pub generation: u64,
}

impl Server {
    pub fn new(seed: u8) -> Self {
        Self {
            root: RootKeys::derive(&Entropy::new([seed; 32]), 0),
            key: SigningKey::from_bytes(&[seed; 32]),
            generation: GEN,
        }
    }

    pub fn id(&self) -> SubjectId {
        self.inception().subject_id()
    }

    pub fn inception(&self) -> Record {
        self.root.inception(NET)
    }

    pub fn delegation(&self) -> Record {
        self.delegation_with(&["announce"], 90)
    }

    pub fn delegation_with(&self, caps: &[&str], days: u64) -> Record {
        self.delegate("node", caps, days)
    }

    /// Gives the working key another slot.
    pub fn delegation_of(&self, slot: &str) -> Record {
        self.delegate(slot, &["announce"], 90)
    }

    fn delegate(&self, slot: &str, caps: &[&str], days: u64) -> Record {
        let delegation = NewDelegation {
            slot: slot.into(),
            generation: self.generation,
            key: Some(PublicKey::ed25519(&self.key.verifying_key())),
            caps: caps.iter().map(|cap| cap.to_string()).collect(),
            not_before: self.generation,
            not_after: self.generation + days * 86_400,
        };
        self.root
            .delegate(NET, self.generation * 1000, &delegation)
            .unwrap()
    }

    /// Replaces the working key with one of a later generation.
    pub fn rotate(&mut self, seed: u8) {
        self.key = SigningKey::from_bytes(&[seed; 32]);
        self.generation += 60;
    }

    pub fn draft(&self, ts: u64, name: &str) -> Draft {
        Draft {
            network: NET,
            kind: "server.announce".into(),
            subject: self.id(),
            tag: Vec::new(),
            ts,
            expires: ts + 15 * MINUTE,
            deleted: false,
            signer: Signer::Slot {
                slot: "node".into(),
                generation: self.generation,
            },
            must: Vec::new(),
            body: Value::Map(vec![(Value::Uint(0), Value::text(name))]),
        }
    }

    pub fn announce(&self, ts: u64, name: &str) -> Record {
        self.draft(ts, name).sign(&self.key).unwrap()
    }

    /// An announcement for one game that names a picture.
    pub fn announce_picture(&self, ts: u64, game: &str, picture: &Picture) -> Record {
        let announcement = Announcement {
            name: "one".into(),
            game: game.into(),
            endpoints: Vec::new(),
            players: 0,
            max_players: 8,
            queue: 0,
            compat: None,
            about: About {
                picture: Some(picture.hash()),
                ..About::default()
            },
            project: None,
            has_join_screen: false,
        };
        let draft = Draft {
            tag: game.into(),
            body: announcement.to_body(),
            ..self.draft(ts, "one")
        };
        draft.sign(&self.key).unwrap()
    }
}

/// The beginning of a PNG file, which is all that a Hub looks at.
pub fn picture(seed: u8, size: usize) -> Picture {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\x02\0\0\0\x01\0".to_vec();
    bytes.resize(size, seed);
    Picture::new(bytes, Size::Screen).unwrap()
}
