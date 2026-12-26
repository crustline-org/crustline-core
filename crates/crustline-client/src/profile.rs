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
use zeroize::Zeroizing;

/// Keeps the file within the limits of the CBOR profile.
const MAX_SERVERS: usize = 1000;

/// Encrypts the file of a player, for example with a key that the operating
/// system keeps (section 6.2 of the architecture plan).
pub trait Protection: Send + Sync {
    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>>;
    fn unseal(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>>;
}

/// Leaves the file readable for every program of the user.
pub struct Unprotected;

impl Protection for Unprotected {
    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>> {
        Ok(plain.to_vec())
    }

    fn unseal(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        Ok(sealed.to_vec().into())
    }
}

pub struct Profile {
    path: PathBuf,
    protection: Box<dyn Protection>,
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
    /// The secret is stored without a password.
    pub fn create(path: &Path, network: Network, secret: Entropy) -> Result<Self> {
        Self::create_protected(path, network, secret, Box::new(Unprotected))
    }

    pub fn create_protected(
        path: &Path,
        network: Network,
        secret: Entropy,
        protection: Box<dyn Protection>,
    ) -> Result<Self> {
        ensure!(
            !path.exists(),
            "{} already contains a player",
            path.display()
        );
        let profile = Self {
            path: path.to_owned(),
            protection,
            network,
            secret,
            servers: BTreeMap::new(),
        };
        profile.save()?;
        Ok(profile)
    }

    pub fn open(path: &Path) -> Result<Self> {
        Self::open_protected(path, Box::new(Unprotected))
    }

    pub fn open_protected(path: &Path, protection: Box<dyn Protection>) -> Result<Self> {
        let sealed =
            std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
        let plain = protection
            .unseal(&sealed)
            .with_context(|| format!("cannot decrypt {}", path.display()))?;
        let (network, secret, servers) =
            read(&plain).with_context(|| format!("{} is damaged", path.display()))?;
        Ok(Self {
            path: path.to_owned(),
            protection,
            network,
            secret,
            servers,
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

    /// The servers that the player has joined, in the order of their ServerIDs.
    pub fn servers(&self) -> impl Iterator<Item = (SubjectId, &SavedServer)> {
        let servers = self.servers.iter();
        servers.map(|(id, server)| (SubjectId(*id), server))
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
        let plain = Zeroizing::new(cbor::encode(&fields));
        private_file::write(&self.path, &self.protection.seal(&plain)?)
    }
}

type Contents = (Network, Entropy, BTreeMap<[u8; 32], SavedServer>);

fn read(bytes: &[u8]) -> Result<Contents> {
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
    Ok((
        Network(network.try_into().ok().context("wrong length")?),
        Entropy::new(secret.try_into().ok().context("wrong length")?),
        servers.collect::<Result<_>>()?,
    ))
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

    struct Mirrored;

    impl Protection for Mirrored {
        fn seal(&self, plain: &[u8]) -> Result<Vec<u8>> {
            Ok(plain.iter().map(|byte| !byte).collect())
        }

        fn unseal(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
            self.seal(sealed).map(Zeroizing::new)
        }
    }

    #[test]
    fn a_protected_profile_needs_its_protection() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("player.profile");
        let secret = Entropy::new([2; 32]);
        Profile::create_protected(&path, Network([1; 8]), secret, Box::new(Mirrored)).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(!bytes.windows(32).any(|part| part == [2; 32]));
        assert!(Profile::open(&path).is_err());
        let mut profile = Profile::open_protected(&path, Box::new(Mirrored)).unwrap();
        let server = SavedServer {
            identity: Vec::new(),
            announcement: vec![3],
        };
        // Saving again does not remove the protection.
        profile.remember(SubjectId([4; 32]), server).unwrap();
        assert!(Profile::open(&path).is_err());
        let again = Profile::open_protected(&path, Box::new(Mirrored)).unwrap();
        assert_eq!(again.servers().count(), 1);
    }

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
