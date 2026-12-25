//! What an installer is made for: whose releases it trusts and which network
//! the server joins.
//!
//! ```toml
//! name = "Example network"
//! test = true
//! network = "0011223344556677"
//! repo_id = "<RepoID>"
//! hubs = ["https://192.0.2.1:8443#<HubID>"]
//! sources = ["https://updates.example/"]
//!
//! [[games]]
//! id = "org.example.game"
//! name = "Example Game"
//! port = 27015
//! query = false
//! ```
//!
//! The first root of the update repository, `1.root.json`, lies beside it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use crust_updater::RepoId;
use crustline_core::record::Network;
use crustline_net::hub::HubAddress;
use crustline_node::home::Home;
use crustline_node::settings::hub_addresses;
use fs_err as fs;
use serde::{Deserialize, Serialize};
use url::Url;

const EMBEDDED: Option<(&str, &[u8])> = include!(concat!(env!("OUT_DIR"), "/embedded.rs"));

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Distribution {
    /// Name of the network, for people.
    pub name: String,
    /// Signed with test keys. Every installation says so.
    #[serde(default)]
    pub test: bool,
    network: String,
    repo_id: String,
    /// Watches a new version for this long instead of ten minutes. Only a test
    /// distribution can say so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trial_seconds: Option<u64>,
    /// Hubs that new servers are published to. They are also asked for updates.
    #[serde(default, with = "hub_addresses")]
    pub hubs: Vec<HubAddress>,
    /// File servers with updates.
    #[serde(default)]
    pub sources: Vec<Url>,
    /// Games that the installer offers. The owner can also name another one.
    #[serde(default)]
    pub games: Vec<Game>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Game {
    pub id: String,
    pub name: String,
    /// The port that servers of this game usually have.
    pub port: u16,
    /// Whether its servers answer the SA-MP query protocol. Then the node asks
    /// the game for the name and the players instead of the owner.
    #[serde(default)]
    pub query: bool,
}

impl Distribution {
    /// Reads the distribution in `directory`, or else the one in this program,
    /// and the first root of its repository.
    pub fn choose(directory: Option<&Path>) -> Result<(Self, Vec<u8>)> {
        let (text, root) = match (directory, EMBEDDED) {
            (Some(directory), _) => (
                fs::read_to_string(directory.join("distribution.toml"))?,
                fs::read(directory.join("1.root.json"))?,
            ),
            (None, Some((text, root))) => (text.to_owned(), root.to_vec()),
            (None, None) => anyhow::bail!(
                "this program was built without a distribution; name one with --distribution"
            ),
        };
        let distribution = Self::parse(&text)?;
        ensure!(
            RepoId::of(&root) == distribution.repo_id()?,
            "the root does not belong to the RepoID of the distribution"
        );
        Ok((distribution, root))
    }

    fn parse(text: &str) -> Result<Self> {
        let distribution: Self = toml::from_str(text).context("the distribution has a mistake")?;
        distribution.repo_id()?;
        distribution.network()?;
        Ok(distribution)
    }

    pub fn repo_id(&self) -> Result<RepoId> {
        self.repo_id
            .parse()
            .context("the distribution has an invalid RepoID")
    }

    /// How long a new version has to work before it stays.
    pub fn trial(&self) -> Duration {
        let seconds = self.trial_seconds.filter(|_| self.test);
        Duration::from_secs(seconds.unwrap_or(600))
    }

    pub fn network(&self) -> Result<Network> {
        let mut network = [0; 8];
        hex::decode_to_slice(&self.network, &mut network)
            .context("the distribution has an invalid network identifier")?;
        Ok(Network(network))
    }

    /// Remembers what an installation was made from.
    pub fn save(&self, home: &Home) -> Result<()> {
        let text = toml::to_string_pretty(self)?;
        crust_updater::files::write_atomically(&path(home), text.as_bytes())?;
        Ok(())
    }

    pub fn load(home: &Home) -> Result<Self> {
        let text = fs::read_to_string(path(home)).context("no node is installed here")?;
        Self::parse(&text)
    }
}

fn path(home: &Home) -> PathBuf {
    home.path().join("trust/distribution.toml")
}
