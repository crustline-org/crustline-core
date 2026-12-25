//! The only module that knows which TUF library is in use.
//!
//! Everything the updater needs from TUF goes through [`Client`], so that the
//! library can be replaced without touching the rest. The same type runs the
//! official conformance tests, see `examples/conformance.rs`.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use jiff::Timestamp;
use sigstore_tuf::transport::FetchFuture;
use sigstore_tuf::{
    Error as LibraryError, MetadataStore, Repository, TrustedMetadataSet, UpdaterConfig,
};

use crate::error::SourceStatus;
use crate::files::{read_optional, write_atomically};
use crate::source::{FetchError, Source};

/// Crustline keeps the metadata of each role within this size, because some
/// networks stall a connection after a small amount of data.
pub const MAX_METADATA_BYTES: u64 = 8192;

/// A file described by verified metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: String,
    pub length: u64,
    pub sha256: [u8; 32],
    /// Where a source keeps the file, relative to its `targets` directory.
    pub stored_path: String,
}

/// The keys and threshold of one role, as declared by verified metadata.
#[derive(Clone, Debug)]
pub struct RoleKeys {
    pub role: String,
    pub threshold: usize,
    pub keys: Vec<PublicKey>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PublicKey {
    pub scheme: String,
    pub public: String,
}

/// Why metadata or a file offered by a source was not accepted.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TufError {
    #[error("{0}")]
    Source(SourceStatus),

    /// Verified metadata could not be saved. Without it a later run could be
    /// led back to older metadata, so this is not ignored.
    #[error("cannot keep verified metadata")]
    Store(#[source] io::Error),
}

/// Where metadata comes from. Nothing it returns is trusted.
pub trait MetadataSource: Send + Sync {
    /// Reads a file of at most `limit` bytes, or returns `None` if there is none.
    fn metadata(
        &self,
        name: &str,
        limit: u64,
    ) -> impl Future<Output = Result<Option<Vec<u8>>, FetchError>> + Send;
}

/// Follows the TUF client workflow against one source.
pub struct Client {
    library: sigstore_tuf::Updater,
    store_failure: Arc<Mutex<Option<io::Error>>>,
}

impl Client {
    /// Saves `root` as the trusted root of a new metadata directory.
    pub fn init(directory: &Path, root: &[u8]) -> Result<(), TufError> {
        TrustedMetadataSet::from_root(root).map_err(|error| classify(&error))?;
        write_atomically(&directory.join("root.json"), root).map_err(TufError::Store)
    }

    /// Starts from the metadata kept in `directory`.
    ///
    /// `max_metadata_bytes` limits every metadata file. `None` leaves the limits
    /// of the library, which only the conformance tests need.
    pub fn open(
        directory: &Path,
        source: impl MetadataSource + 'static,
        max_metadata_bytes: Option<u64>,
    ) -> Result<Self, TufError> {
        let root = read_optional(&directory.join("root.json"))
            .and_then(|root| root.ok_or_else(|| io::ErrorKind::NotFound.into()))
            .map_err(TufError::Store)?;
        let mut config = UpdaterConfig::default();
        if let Some(limit) = max_metadata_bytes {
            config.root_max_length = limit;
            config.timestamp_max_length = limit;
            config.snapshot_max_length = limit;
            config.targets_max_length = limit;
        }
        let store = Directory {
            path: directory.to_owned(),
            failure: Arc::default(),
        };
        let store_failure = Arc::clone(&store.failure);
        let library = sigstore_tuf::Updater::new(Adapter(source), &root)
            .map_err(|error| classify(&error))?
            .with_config(config)
            .with_store(store);
        Ok(Self {
            library,
            store_failure,
        })
    }

    /// Brings the top-level metadata up to date and verifies it as of `now`.
    pub async fn refresh(&mut self, now: Timestamp) -> Result<(), TufError> {
        let result = self.library.refresh(now).await;
        self.finish(result)
    }

    /// Looks up a file by following delegations from the top-level targets.
    pub async fn target(&mut self, path: &str, now: Timestamp) -> Result<Option<Target>, TufError> {
        let result = self.library.get_target_info(path, now).await;
        let Some(found) = self.finish(result)? else {
            return Ok(None);
        };
        let consistent = self.library.trusted().root().consistent_snapshot;
        to_target(path, &found, consistent).map(Some)
    }

    /// Lists the files in the directory that belongs to a delegated role.
    ///
    /// The role is reached through its delegation like any other file, so its
    /// threshold has been checked. Files it names elsewhere are left out.
    pub async fn list(&mut self, role: &str, now: Timestamp) -> Result<Vec<Target>, TufError> {
        // Looking up a name in the directory loads and verifies the role.
        self.target(&format!("{role}/-"), now).await?;
        let Some(targets) = self.library.trusted().targets_role(role) else {
            return Ok(Vec::new());
        };
        let paths: Vec<String> = targets.targets.keys().cloned().collect();

        let mut files = Vec::new();
        for path in paths {
            let is_own = path
                .strip_prefix(role)
                .and_then(|rest| rest.strip_prefix('/'))
                .is_some_and(|name| !name.contains('/'));
            if is_own {
                files.extend(self.target(&path, now).await?);
            }
        }
        Ok(files)
    }

    /// The roles to which the top-level targets delegate.
    #[must_use]
    pub fn delegated_roles(&self) -> Vec<String> {
        let targets = self.library.trusted().targets_role("targets");
        targets
            .and_then(|targets| targets.delegations.as_ref())
            .map(|delegations| delegations.roles.iter().map(|role| role.name.clone()))
            .map(Iterator::collect)
            .unwrap_or_default()
    }

    /// The version of the verified timestamp, which grows with every publication.
    #[must_use]
    pub fn timestamp_version(&self) -> Option<u64> {
        let timestamp = self.library.trusted().timestamp();
        timestamp.map(|timestamp| timestamp.version)
    }

    /// The keys of every role that the root and the top-level targets declare.
    ///
    /// Identifiers without a key are skipped: they cannot sign anything.
    #[must_use]
    pub fn role_keys(&self) -> Vec<RoleKeys> {
        let trusted = self.library.trusted();
        let describe = |role: &str, threshold, keyids: &[String], keys: &_| {
            let find = |keyid: &String| {
                let key: Option<&sigstore_tuf::Key> = std::collections::BTreeMap::get(keys, keyid);
                key.map(|key| PublicKey {
                    scheme: key.scheme.clone(),
                    public: key.keyval.public.clone(),
                })
            };
            RoleKeys {
                role: role.to_owned(),
                threshold,
                keys: keyids.iter().filter_map(find).collect(),
            }
        };

        let root = trusted.root();
        let mut roles: Vec<RoleKeys> = root
            .roles
            .iter()
            .map(|(name, role)| describe(name, role.threshold, &role.keyids, &root.keys))
            .collect();
        let targets = trusted.targets_role("targets");
        if let Some(delegations) = targets.and_then(|targets| targets.delegations.as_ref()) {
            roles.extend(
                delegations.roles.iter().map(|role| {
                    describe(&role.name, role.threshold, &role.keyids, &delegations.keys)
                }),
            );
        }
        roles
    }

    fn finish<T>(&self, result: sigstore_tuf::Result<T>) -> Result<T, TufError> {
        let value = result.map_err(|error| classify(&error))?;
        // The library only logs a failed write, so the store reports it here.
        let failure = self
            .store_failure
            .lock()
            .expect("no panics while held")
            .take();
        failure.map_or(Ok(value), |error| Err(TufError::Store(error)))
    }
}

fn to_target(
    path: &str,
    found: &sigstore_tuf::TargetFile,
    consistent_snapshot: bool,
) -> Result<Target, TufError> {
    let rejected = || {
        let text = format!("{path:?} has no valid SHA-256 hash");
        TufError::Source(SourceStatus::Rejected(text))
    };
    let digest = found.hashes.get("sha256").ok_or_else(rejected)?;
    let mut sha256 = [0; 32];
    hex::decode_to_slice(digest, &mut sha256).map_err(|_| rejected())?;
    let stored_path = match path.rsplit_once('/') {
        _ if !consistent_snapshot => path.to_owned(),
        Some((directory, name)) => format!("{directory}/{digest}.{name}"),
        None => format!("{digest}.{path}"),
    };
    Ok(Target {
        path: path.to_owned(),
        length: found.length,
        sha256,
        stored_path,
    })
}

fn classify(error: &LibraryError) -> TufError {
    TufError::Source(match error {
        LibraryError::Rollback { .. } => SourceStatus::Behind,
        LibraryError::Expired { .. } => SourceStatus::Expired,
        LibraryError::Transport { message, source } => {
            let cause = source.as_ref().and_then(|cause| cause.downcast_ref());
            match cause {
                Some(FetchError::TooLarge(_)) => SourceStatus::Rejected(message.clone()),
                Some(_) | None => SourceStatus::Unreachable(message.clone()),
            }
        }
        other => SourceStatus::Rejected(other.to_string()),
    })
}

impl MetadataSource for Source {
    async fn metadata(&self, name: &str, limit: u64) -> Result<Option<Vec<u8>>, FetchError> {
        Source::metadata(self, name, limit).await
    }
}

/// Presents a source to the library.
struct Adapter<S>(S);

impl<S: MetadataSource> Repository for Adapter<S> {
    fn fetch_metadata<'a>(&'a self, name: &'a str, max_length: u64) -> FetchFuture<'a> {
        Box::pin(async move {
            self.0.metadata(name, max_length).await.map_err(|error| {
                LibraryError::transport_with_source(format!("{name}: {error}"), error)
            })
        })
    }

    fn fetch_target<'a>(&'a self, path: &'a str, _: u64) -> FetchFuture<'a> {
        // The library would hold the whole file in memory. The updater streams
        // release files to disk instead and never asks the library for them.
        Box::pin(async move { Err(LibraryError::transport(format!("{path}: not supported"))) })
    }
}

/// Keeps the latest verified version of each metadata file.
///
/// The newest root replaces the previous one, so a node that was switched off
/// for years continues from the last root it verified.
struct Directory {
    path: PathBuf,
    failure: Arc<Mutex<Option<io::Error>>>,
}

impl MetadataStore for Directory {
    fn load(&self, name: &str) -> sigstore_tuf::Result<Option<Vec<u8>>> {
        read_optional(&self.path.join(name))
            .map_err(|error| LibraryError::io(format!("reading {name}"), error))
    }

    fn store(&self, name: &str, content: &[u8]) -> sigstore_tuf::Result<()> {
        // The library also offers copies under versioned names. They are not needed.
        let versioned = name.contains('/')
            || name
                .split_once('.')
                .is_some_and(|(first, _)| first.parse::<u64>().is_ok());
        if !versioned && let Err(error) = write_atomically(&self.path.join(name), content) {
            *self.failure.lock().expect("no panics while held") = Some(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(name: &str) -> bool {
        let directory = tempfile::tempdir().unwrap();
        let store = Directory {
            path: directory.path().to_owned(),
            failure: Arc::default(),
        };
        store.store(name, b"{}").unwrap();
        store.load(name).unwrap().is_some()
    }

    #[test]
    fn keeps_one_copy_of_each_role() {
        assert!(stored("timestamp.json"));
        assert!(stored("stable.json"));
        assert!(!stored("3.snapshot.json"));
        assert!(!stored("root_history/2.root.json"));
    }

    #[test]
    fn keeps_a_role_whose_encoded_name_starts_with_a_dot() {
        assert!(stored("..%2Frole.json"));
    }

    #[test]
    fn reports_metadata_that_could_not_be_saved() {
        let directory = tempfile::tempdir().unwrap();
        let blocked = directory.path().join("file");
        std::fs::write(&blocked, b"").unwrap();
        let store = Directory {
            path: blocked,
            failure: Arc::default(),
        };
        store.store("timestamp.json", b"{}").unwrap();
        assert!(store.failure.lock().unwrap().is_some());
    }
}
