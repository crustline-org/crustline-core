//! What the client keeps for a player: the account secret and the servers
//! that the player has joined.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use crustline_core::announcement::{Announcement, Endpoint};
use crustline_core::cbor::{self, Value};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, Record, SubjectId};
use crustline_net::private_file;

/// Keeps the file within the limits of the CBOR profile.
const MAX_SERVERS: usize = 1000;

/// The secret is stored without a password. The architecture plan requires
/// protection by the operating system or a password (section 6.2), which is
/// not implemented yet.
pub struct Profile {
    path: PathBuf,
    network: Network,
    secret: Entropy,
    servers: BTreeMap<[u8; 32], SavedServer>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedServer {
    pub identity: Vec<Vec<u8>>,
    /// The last announcement that led to the server. It has probably expired,
    /// but its addresses are still the best guess.
    pub announcement: Vec<u8>,
}

impl SavedServer {
    pub fn announcement(&self) -> Option<Announcement> {
        let record = Record::parse(&self.announcement).ok()?;
        Announcement::from_record(&record)
    }

    pub fn endpoints(&self) -> Vec<Endpoint> {
        self.announcement()
            .map_or(Vec::new(), |announcement| announcement.endpoints)
    }
}

impl Profile {
    pub fn create(path: &Path, network: Network, secret: Entropy) -> Result<Self> {
        ensure!(
            !path.exists(),
            "{} already contains a player",
            path.display()
        );
        let profile = Self {
            path: path.to_owned(),
            network,
            secret,
            servers: BTreeMap::new(),
        };
        profile.save()?;
        Ok(profile)
    }

    pub fn open(path: &Path) -> Result<Self> {
        let bytes =
            std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
        let profile = read(&bytes).with_context(|| format!("{} is damaged", path.display()))?;
        Ok(Self {
            path: path.to_owned(),
            ..profile
        })
    }

    pub fn network(&self) -> Network {
        self.network
    }

    pub fn secret(&self) -> &Entropy {
        &self.secret
    }

    pub fn server(&self, id: SubjectId) -> Option<&SavedServer> {
        self.servers.get(&id.0)
    }

    pub fn remember(&mut self, id: SubjectId, server: SavedServer) -> Result<()> {
        ensure!(
            self.servers.len() < MAX_SERVERS || self.servers.contains_key(&id.0),
            "too many saved servers"
        );
        self.servers.insert(id.0, server);
        self.save()
    }

    fn save(&self) -> Result<()> {
        // Each server is encoded on its own, so that the limits of the CBOR
        // profile apply to one server and not to all of them together.
        let servers = self.servers.iter().map(|(id, server)| {
            let identity = server.identity.iter().cloned().map(Value::Bytes);
            Value::Bytes(cbor::encode(&Value::Array(vec![
                Value::Bytes(id.to_vec()),
                Value::Array(identity.collect()),
                Value::Bytes(server.announcement.clone()),
            ])))
        });
        let fields = Value::Array(vec![
            Value::Bytes(self.network.0.into()),
            Value::Bytes(self.secret.as_bytes().to_vec()),
            Value::Array(servers.collect()),
        ]);
        private_file::write(&self.path, &cbor::encode(&fields))
    }
}

fn read(bytes: &[u8]) -> Result<Profile> {
    let [
        Value::Bytes(network),
        Value::Bytes(secret),
        Value::Array(servers),
    ] = array(bytes)?
    else {
        bail!("unexpected fields");
    };
    let servers = servers.into_iter().map(|server| match server {
        Value::Bytes(server) => read_server(&server),
        _ => bail!("unexpected fields"),
    });
    Ok(Profile {
        path: PathBuf::new(),
        network: Network(network.try_into().ok().context("wrong length")?),
        secret: Entropy::new(secret.try_into().ok().context("wrong length")?),
        servers: servers.collect::<Result<_>>()?,
    })
}

fn read_server(bytes: &[u8]) -> Result<([u8; 32], SavedServer)> {
    let [
        Value::Bytes(id),
        Value::Array(identity),
        Value::Bytes(announcement),
    ] = array(bytes)?
    else {
        bail!("unexpected fields");
    };
    let identity = identity.into_iter().map(|record| match record {
        Value::Bytes(wire) => Ok(wire),
        _ => bail!("unexpected fields"),
    });
    let server = SavedServer {
        identity: identity.collect::<Result<_>>()?,
        announcement,
    };
    Ok((id.try_into().ok().context("wrong length")?, server))
}

fn array<const N: usize>(bytes: &[u8]) -> Result<[Value; N]> {
    match cbor::decode(bytes) {
        Ok(Value::Array(items)) => items.try_into().ok().context("unexpected fields"),
        _ => bail!("not a CBOR array"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_profile_can_be_read_again() {
        let path = std::env::temp_dir().join(format!("crustline-{}.profile", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let server = SavedServer {
            identity: vec![vec![1], vec![2]],
            announcement: vec![3],
        };
        let id = |index: usize| {
            let mut id = [0; 32];
            id[..8].copy_from_slice(&index.to_be_bytes());
            id
        };
        let mut profile = Profile::create(&path, Network([1; 8]), Entropy::new([2; 32])).unwrap();
        profile.servers = (1..MAX_SERVERS)
            .map(|index| (id(index), server.clone()))
            .collect();
        profile.remember(SubjectId(id(0)), server.clone()).unwrap();
        let one_more = profile.remember(SubjectId(id(MAX_SERVERS)), server.clone());
        assert!(one_more.is_err());
        let again = Profile::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(again.servers.len(), MAX_SERVERS);
        assert_eq!(again.server(SubjectId(id(5))), Some(&server));
        assert_eq!(again.secret().as_bytes(), &[2; 32]);
    }
}
