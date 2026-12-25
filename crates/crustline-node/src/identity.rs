//! The identity of a server on this machine.
//!
//! The recovery phrase is shown once and never stored. The machine keeps only
//! a working key, which the owner can replace with the phrase.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use crustline_core::DELTA_MS;
use crustline_core::announcement::{self, Announcement};
use crustline_core::cbor::{self, Value};
use crustline_core::identity::{ANNOUNCE, D_MAX, Identity, NewDelegation, RootKeys};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Draft, Network, Record, Signer, SubjectId};
use crustline_core::signature::PublicKey;
use ed25519_dalek::SigningKey;

const SLOT: &str = "node";

pub struct ServerIdentity {
    path: PathBuf,
    key: SigningKey,
    generation: u64,
    inception: Record,
    delegation: Record,
    last_ts: u64,
}

/// Creates 32 random bytes for a new recovery phrase.
pub fn new_entropy() -> Result<Entropy> {
    random().map(Entropy::new)
}

fn random() -> Result<[u8; 32]> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|error| anyhow::anyhow!("no random numbers: {error}"))?;
    Ok(bytes)
}

impl ServerIdentity {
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
            caps: vec![ANNOUNCE.into()],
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
            ],
        ) = <[Value; 4]>::try_from(fields)
        else {
            bail!("unexpected fields");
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
        })
    }

    pub fn id(&self) -> SubjectId {
        self.inception.subject_id()
    }

    pub fn network(&self) -> Network {
        self.inception.network()
    }

    /// The records that prove the working key.
    pub fn records(&self) -> [&Record; 2] {
        [&self.inception, &self.delegation]
    }

    /// Signs an announcement, or the withdrawal of all earlier ones.
    pub fn announce(&mut self, announcement: Option<&Announcement>, now: u64) -> Result<Record> {
        // With a clock that went back, the record would seem older than the
        // previous one, or expire at once.
        ensure!(
            now + DELTA_MS >= self.last_ts,
            "the system clock is behind the last announcement"
        );
        let ts = now.max(self.last_ts + 1);
        let draft = Draft {
            network: self.network(),
            kind: announcement::KIND.into(),
            subject: self.id(),
            tag: Vec::new(),
            ts,
            expires: ts + announcement::LIFETIME_MS,
            deleted: announcement.is_none(),
            signer: Signer::Slot {
                slot: SLOT.into(),
                generation: self.generation,
            },
            must: Vec::new(),
            body: announcement.map_or(Value::Map(Vec::new()), Announcement::to_body),
        };
        let record = draft
            .sign(&self.key)
            .map_err(|code| anyhow::anyhow!("the announcement is not valid: {code}"))?;
        // Saved first, so that the same time is never signed twice.
        let previous = std::mem::replace(&mut self.last_ts, ts);
        if let Err(error) = self.save() {
            self.last_ts = previous;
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
        ]);
        let mut temporary = self.path.clone().into_os_string();
        temporary.push(".new");
        let mut file = create_private(Path::new(&temporary))
            .with_context(|| format!("cannot write beside {}", self.path.display()))?;
        file.write_all(&cbor::encode(&fields))?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, &self.path)?;
        Ok(())
    }
}

/// Creates a file that other users of the machine cannot read. On Windows,
/// the permissions of the directory apply.
fn create_private(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}
