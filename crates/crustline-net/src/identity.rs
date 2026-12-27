//! The identity of a server or Hub on this machine.
//!
//! The recovery phrase is shown once and never stored. The machine keeps only
//! a working key, which the owner can replace with the phrase.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use crustline_core::DELTA_MS;
use crustline_core::announcement::{self, Announcement};
use crustline_core::cbor::{self, Value};
use crustline_core::hub_announcement::{self, HubAnnouncement};
use crustline_core::identity::{ANNOUNCE, D_MAX, ENDPOINT, Identity, NewDelegation, RootKeys};
use crustline_core::phrase::Entropy;
use crustline_core::profile::{self, JoinScreen};
use crustline_core::project::{self, Project};
use crustline_core::record::{Draft, Network, Record, Signer, SubjectId};
use crustline_core::signature::PublicKey;
use ed25519_dalek::SigningKey;

use crate::{private_file, random};

/// The slot of the working key.
pub const SLOT: &str = crustline_core::identity::NODE_SLOT;

/// An identity with the working key of this machine.
pub struct LocalIdentity {
    path: PathBuf,
    key: SigningKey,
    generation: u64,
    inception: Record,
    delegation: Record,
    last_ts: u64,
    last_game: Option<String>,
}

/// Creates 32 random bytes for a new recovery phrase.
pub fn new_entropy() -> Result<Entropy> {
    random().map(Entropy::new)
}

impl LocalIdentity {
    /// Derives the identity from the phrase and gives this machine a new
    /// working key. Other machines with the same identity lose theirs.
    pub fn create(path: &Path, network: Network, entropy: &Entropy, now: u64) -> Result<Self> {
        ensure!(
            !path.exists(),
            "{} already contains an identity",
            path.display()
        );
        let root = RootKeys::derive(entropy, 0);
        let key = SigningKey::from_bytes(&random()?);
        let generation = now / 1000;
        let delegation = NewDelegation {
            slot: SLOT.into(),
            generation,
            key: Some(PublicKey::ed25519(&key.verifying_key())),
            caps: vec![ANNOUNCE.into(), ENDPOINT.into()],
            not_before: generation,
            not_after: generation + D_MAX,
        };
        let delegation = root.delegate(network, now, &delegation);
        let identity = Self {
            path: path.to_owned(),
            key,
            generation,
            inception: root.inception(network),
            delegation: delegation.map_err(|code| anyhow::anyhow!("cannot delegate: {code}"))?,
            last_ts: 0,
            last_game: None,
        };
        identity.save()?;
        Ok(identity)
    }

    pub fn open(path: &Path) -> Result<Self> {
        let bytes = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
        Self::read(path, &bytes).with_context(|| format!("{} is damaged", path.display()))
    }

    fn read(path: &Path, bytes: &[u8]) -> Result<Self> {
        let Ok(Value::Array(fields)) = cbor::decode(bytes) else {
            bail!("not a CBOR array");
        };
        let Ok(
            [
                Value::Bytes(key),
                Value::Bytes(inception),
                Value::Bytes(delegation),
                Value::Uint(last_ts),
                last_game,
            ],
        ) = <[Value; 5]>::try_from(fields)
        else {
            bail!("unexpected fields");
        };
        let last_game = match last_game {
            Value::Text(game) => Some(game),
            Value::Null => None,
            _ => bail!("unexpected fields"),
        };
        let parse = |wire: &[u8]| {
            Record::parse(wire).map_err(|code| anyhow::anyhow!("a record is refused: {code}"))
        };
        let (inception, delegation) = (parse(&inception)?, parse(&delegation)?);
        let mut identity = Identity::restore(&inception)
            .map_err(|code| anyhow::anyhow!("the inception is refused: {code}"))?;
        identity
            .restore_delegation(&delegation)
            .map_err(|code| anyhow::anyhow!("the delegation is refused: {code}"))?;
        Ok(Self {
            path: path.to_owned(),
            key: SigningKey::from_bytes(&key.try_into().ok().context("wrong length of the key")?),
            generation: identity.generation(SLOT).context("no working key")?,
            inception,
            delegation,
            last_ts,
            last_game,
        })
    }

    pub fn id(&self) -> SubjectId {
        self.inception.subject_id()
    }

    pub fn network(&self) -> Network {
        self.inception.network()
    }

    /// The secret working key.
    pub fn key(&self) -> &SigningKey {
        &self.key
    }

    /// The records that prove the working key.
    pub fn records(&self) -> [&Record; 2] {
        [&self.inception, &self.delegation]
    }

    /// The game that was announced last, even before a restart.
    pub fn last_game(&self) -> Option<&str> {
        self.last_game.as_deref()
    }

    pub fn announce(&mut self, announcement: &Announcement, now: u64) -> Result<Record> {
        self.sign_for_game(&announcement.game, Some(announcement.to_body()), now)
    }

    /// Signs the deletion of all earlier announcements for the game.
    pub fn withdraw(&mut self, game: &str, now: u64) -> Result<Record> {
        self.sign_for_game(game, None, now)
    }

    /// For the server that leads a project.
    pub fn announce_project(&mut self, project: &Project, now: u64) -> Result<Record> {
        let kind = (project::KIND, project::LIFETIME_MS);
        self.sign(kind, Some(&project.game), Some(project.to_body()), now)
    }

    /// How the server looks while a player waits to come in.
    pub fn announce_join_screen(
        &mut self,
        game: &str,
        screen: &JoinScreen,
        now: u64,
    ) -> Result<Record> {
        let kind = (profile::KIND, profile::LIFETIME_MS);
        self.sign(kind, Some(game), Some(screen.to_body()), now)
    }

    /// For the identity of a Hub.
    pub fn announce_hub(&mut self, announcement: &HubAnnouncement, now: u64) -> Result<Record> {
        let kind = (hub_announcement::KIND, hub_announcement::LIFETIME_MS);
        self.sign(kind, None, Some(announcement.to_body()), now)
    }

    fn sign_for_game(&mut self, game: &str, body: Option<Value>, now: u64) -> Result<Record> {
        let kind = (announcement::KIND, announcement::LIFETIME_MS);
        self.sign(kind, Some(game), body, now)
    }

    fn sign(
        &mut self,
        (kind, lifetime): (&str, u64),
        game: Option<&str>,
        body: Option<Value>,
        now: u64,
    ) -> Result<Record> {
        // With a clock that went back, the record would seem older than the
        // previous one, or expire at once.
        ensure!(
            now + DELTA_MS >= self.last_ts,
            "the system clock is behind the last announcement"
        );
        let ts = now.max(self.last_ts + 1);
        let draft = Draft {
            network: self.network(),
            kind: kind.into(),
            subject: self.id(),
            tag: game.unwrap_or_default().into(),
            ts,
            expires: ts + lifetime,
            deleted: body.is_none(),
            signer: Signer::Slot {
                slot: SLOT.into(),
                generation: self.generation,
            },
            must: Vec::new(),
            body: body.unwrap_or(Value::Map(Vec::new())),
        };
        let record = draft
            .sign(&self.key)
            .map_err(|code| anyhow::anyhow!("the announcement is not valid: {code}"))?;
        // Saved first, so that the same time is never signed twice.
        let last_ts = std::mem::replace(&mut self.last_ts, ts);
        let last_game = self.last_game.clone();
        if let Some(game) = game {
            self.last_game = Some(game.into());
        }
        if let Err(error) = self.save() {
            (self.last_ts, self.last_game) = (last_ts, last_game);
            return Err(error);
        }
        Ok(record)
    }

    fn save(&self) -> Result<()> {
        let fields = Value::Array(vec![
            Value::Bytes(self.key.to_bytes().into()),
            Value::Bytes(self.inception.wire().into()),
            Value::Bytes(self.delegation.wire().into()),
            Value::Uint(self.last_ts),
            self.last_game.as_ref().map_or(Value::Null, Value::text),
        ]);
        private_file::write(&self.path, &cbor::encode(&fields))
    }
}
