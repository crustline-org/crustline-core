//! Which programs may use the local API, and for what.
//!
//! An adapter connects a game server to the node. The owner gives each one a
//! token of its own with `crustd adapter add`. The file contains only hashes of
//! the tokens, so it does not have to be kept secret.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use crustline_net::random;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use tokio::sync::watch;

/// How soon the running node notices a change of the file.
const INTERVAL: Duration = Duration::from_secs(1);
const MAX_NAME: usize = 64;

/// What an adapter may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Right {
    /// Tell the name and the players of the server.
    Status,
    /// Let players in who have signed in.
    Auth,
    /// Hear of bans.
    Events,
    /// See, make and lift bans, and see who is at the door. For an adapter that
    /// keeps the bans of the game and those of the node the same.
    Bans,
}

impl Right {
    pub fn name(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Auth => "auth",
            Self::Events => "events",
            Self::Bans => "bans",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adapter {
    /// SHA-256 of the token.
    token_hash: String,
    pub rights: BTreeSet<Right>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Adapters {
    #[serde(default)]
    adapters: BTreeMap<String, Adapter>,
}

/// Where a node without an installation keeps its adapters.
pub fn file_beside(identity: &Path) -> PathBuf {
    identity.with_extension("adapters")
}

impl Adapters {
    /// Without a file, there are none.
    pub fn load(path: &Path) -> Result<Self> {
        let text = match fs::read_to_string(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            text => text.with_context(|| format!("cannot read {}", path.display()))?,
        };
        toml::from_str(&text).with_context(|| format!("{} has a mistake", path.display()))
    }

    /// Replaces the file in one step.
    pub fn save(&self, path: &Path) -> Result<()> {
        let directory = match path.parent() {
            Some(parent) if parent != Path::new("") => parent,
            _ => Path::new("."),
        };
        let mut file = NamedTempFile::new_in(directory)
            .with_context(|| format!("cannot write to {}", directory.display()))?;
        file.write_all(toml::to_string_pretty(self)?.as_bytes())?;
        // An administrator may write the file for the user of the node.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let readable = fs::Permissions::from_mode(0o644);
            file.as_file().set_permissions(readable)?;
        }
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }

    /// Adds an adapter and returns its token, which is not kept.
    pub fn add(&mut self, name: &str, rights: impl IntoIterator<Item = Right>) -> Result<String> {
        let is_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        ensure!(
            (1..=MAX_NAME).contains(&name.len()) && name.chars().all(is_name),
            "the name consists of up to {MAX_NAME} letters, digits, dots and dashes"
        );
        ensure!(
            !self.adapters.contains_key(name),
            "there is already an adapter {name:?}; remove it first to get a new token"
        );
        let token = hex::encode(random::<32>()?);
        let adapter = Adapter {
            token_hash: hash(&token),
            rights: rights.into_iter().collect(),
        };
        self.adapters.insert(name.into(), adapter);
        Ok(token)
    }

    /// Returns whether there was such an adapter.
    pub fn remove(&mut self, name: &str) -> bool {
        self.adapters.remove(name).is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.adapters.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Adapter)> {
        let adapters = self.adapters.iter();
        adapters.map(|(name, adapter)| (name.as_str(), adapter))
    }

    /// The adapter with this token.
    pub fn find(&self, token: &str) -> Option<&Adapter> {
        let hash = hash(token);
        let mut adapters = self.adapters.values();
        adapters.find(|adapter| adapter.token_hash == hash)
    }
}

fn hash(token: &str) -> String {
    hex::encode(Sha256::digest(token))
}

/// Follows the file for as long as somebody reads the result. While the file
/// cannot be used, nobody has access.
pub fn follow(path: PathBuf) -> watch::Receiver<Adapters> {
    let (sender, receiver) = watch::channel(Adapters::default());
    tokio::spawn(async move {
        let mut is_failing = false;
        loop {
            let adapters = Adapters::load(&path);
            if let (Err(error), false) = (&adapters, is_failing) {
                eprintln!("no adapter has access: {error:#}");
            }
            is_failing = adapters.is_err();
            let adapters = adapters.unwrap_or_default();
            sender.send_if_modified(|known| {
                let is_changed = *known != adapters;
                *known = adapters;
                is_changed
            });
            tokio::select! {
                () = tokio::time::sleep(INTERVAL) => {}
                () = sender.closed() => return,
            }
        }
    });
    receiver
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_adapter_is_known_by_its_token() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.adapters");
        let mut adapters = Adapters::load(&path).unwrap();
        assert!(adapters.is_empty());
        let token = adapters.add("game", [Right::Auth]).unwrap();
        adapters.save(&path).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains(&token));

        let mut adapters = Adapters::load(&path).unwrap();
        let found = adapters.find(&token).unwrap();
        assert_eq!(found.rights, BTreeSet::from([Right::Auth]));
        assert_eq!(adapters.find(""), None);
        assert_eq!(adapters.find(&found.token_hash), None);
        assert!(adapters.remove("game"));
        assert_eq!(adapters.find(&token), None);
    }

    #[test]
    fn a_name_cannot_be_used_twice() {
        let mut adapters = Adapters::default();
        adapters.add("game", []).unwrap();
        assert!(adapters.add("game", []).is_err());
        assert!(adapters.add("", []).is_err());
        assert!(adapters.add("a b", []).is_err());
    }
}
