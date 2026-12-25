//! Game servers that publish records.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use crustline_core::cbor::Value;
use crustline_core::identity::{NewDelegation, RootKeys};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Draft, Record, Signer};
use crustline_core::signature::PublicKey;
use ed25519_dalek::SigningKey;

use crate::NETWORK;

pub struct Server {
    root: RootKeys,
    key: SigningKey,
    generation: u64,
    ts: u64,
}

impl Server {
    pub fn new(index: usize) -> Self {
        let mut seed = [0; 32];
        seed[..8].copy_from_slice(&(index as u64).to_be_bytes());
        Self {
            root: RootKeys::derive(&Entropy::new(seed), 0),
            key: SigningKey::from_bytes(&seed),
            generation: now() / 1000,
            ts: 0,
        }
    }

    pub fn inception(&self) -> Record {
        self.root.inception(NETWORK)
    }

    pub fn delegation(&self) -> Record {
        let delegation = NewDelegation {
            slot: "node".into(),
            generation: self.generation,
            key: Some(PublicKey::ed25519(&self.key.verifying_key())),
            caps: vec!["announce".into()],
            not_before: self.generation,
            not_after: self.generation + 90 * 86_400,
        };
        self.root
            .delegate(NETWORK, self.generation * 1000, &delegation)
            .expect("the delegation is valid")
    }

    /// Replaces the delegation. The next announcement needs the new one.
    pub fn renew_delegation(&mut self) -> Record {
        self.generation += 1;
        self.delegation()
    }

    pub fn announce(&mut self) -> Result<Record> {
        self.ts = now().max(self.ts + 1);
        // About as much as a real announcement: addresses, name, version, map
        // and player counts.
        self.sign_announcement(&"x".repeat(250), false)
    }

    /// Takes the announcement back.
    pub fn withdraw(&mut self) -> Result<Record> {
        self.ts = now().max(self.ts + 1);
        self.sign_announcement("", true)
    }

    /// Two different announcements for the same moment, which an honest
    /// server never signs.
    pub fn contradict(&mut self) -> Result<[Record; 2]> {
        self.ts = now().max(self.ts + 1);
        Ok([
            self.sign_announcement("one", false)?,
            self.sign_announcement("another", false)?,
        ])
    }

    fn sign_announcement(&self, text: &str, deleted: bool) -> Result<Record> {
        let body = if deleted {
            Value::Map(Vec::new())
        } else {
            Value::Map(vec![(Value::Uint(0), Value::text(text))])
        };
        let draft = Draft {
            network: NETWORK,
            kind: "server.announce".into(),
            subject: self.inception().subject_id(),
            tag: b"org.example.game".to_vec(),
            ts: self.ts,
            expires: self.ts + 15 * 60_000,
            deleted,
            signer: Signer::Slot {
                slot: "node".into(),
                generation: self.generation,
            },
            must: Vec::new(),
            body,
        };
        draft
            .sign(&self.key)
            .ok()
            .context("the announcement is valid")
    }
}

pub fn now() -> u64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);
    elapsed.map_or(0, |elapsed| elapsed.as_millis() as u64)
}
