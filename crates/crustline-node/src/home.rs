//! The directory of an installed node.
//!
//! ```text
//! <home>/config/crustd.toml      settings of the owner
//! <home>/config/adapters.toml    programs that may use the local API
//! <home>/keys/server.identity    working key of the server
//! <home>/keys/hub.identity       working key of the Hub, if there is one
//! <home>/data/                   databases, which can be large, and known Hubs
//! <home>/trust/first-root.json   the update repository that the owner trusts
//! <home>/state/updates.json      what is known about updates
//! ```
//!
//! The updater keeps its files in the same directory. The account that `crustd`
//! runs under may write only to `config`, `keys` and `data`.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Home(PathBuf);

impl Home {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self(directory.into())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The directories that the node writes to.
    pub fn writable(&self) -> [PathBuf; 3] {
        ["config", "keys", "data"].map(|name| self.0.join(name))
    }

    pub fn settings(&self) -> PathBuf {
        self.0.join("config/crustd.toml")
    }

    pub fn adapters(&self) -> PathBuf {
        self.0.join("config/adapters.toml")
    }

    pub fn server_identity(&self) -> PathBuf {
        self.0.join("keys/server.identity")
    }

    pub fn hub_identity(&self) -> PathBuf {
        self.0.join("keys/hub.identity")
    }

    pub fn accounts(&self) -> PathBuf {
        self.0.join("data/accounts.db")
    }

    /// The Hubs that have answered before.
    pub fn hub_list(&self) -> PathBuf {
        self.0.join("data/hubs.txt")
    }

    pub fn hub_database(&self) -> PathBuf {
        self.0.join("data/hub.db")
    }

    pub fn hub_mirror(&self) -> PathBuf {
        self.0.join("data/mirror")
    }

    pub fn update_report(&self) -> PathBuf {
        self.0.join("state/updates.json")
    }

    pub fn trusted_root(&self) -> PathBuf {
        self.0.join("trust/first-root.json")
    }
}
