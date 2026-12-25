//! The mirrored copy of one repository.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crust_updater::files::{persist, sync_directory, write_atomically};
use crust_updater::tuf::{Client, MAX_METADATA_BYTES, MetadataSource, Target, TufError};
use crust_updater::{FetchError, SourceStatus, check_keys};
use fs_err as fs;
use jiff::Timestamp;
use sha2::{Digest, Sha256};
use tempfile::{NamedTempFile, TempDir};

use crate::layout::{current_metadata, is_safe_name};

/// A release file is far smaller. Bounds the disk space one upload can take.
const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum Refusal {
    #[error("newer metadata is already known")]
    Behind,

    #[error("{0}")]
    Invalid(String),

    #[error("the mirror cannot save files")]
    Internal(#[from] io::Error),
}

pub(crate) struct Repository {
    /// Served to everyone. Only verified files get here.
    public: PathBuf,
    incoming: PathBuf,
    /// The files that the current metadata lists, by their stored path.
    listed: Mutex<BTreeMap<String, Target>>,
    /// Held while metadata is replaced.
    replacing: tokio::sync::Mutex<()>,
}

impl Repository {
    /// Continues with what is in `directory`, or starts from `first_root`.
    pub(crate) async fn open(
        directory: &Path,
        first_root: &[u8],
        now: Timestamp,
    ) -> io::Result<Self> {
        let repository = Self {
            public: directory.join("public"),
            incoming: directory.join("incoming"),
            listed: Mutex::default(),
            replacing: tokio::sync::Mutex::default(),
        };
        // Leftovers of interrupted uploads.
        if repository.incoming.exists() {
            fs::remove_dir_all(&repository.incoming)?;
        }
        fs::create_dir_all(&repository.incoming)?;
        fs::create_dir_all(repository.targets())?;
        write_atomically(&repository.metadata().join("1.root.json"), first_root)?;

        let own = current_metadata(&repository.metadata())?;
        let own = own.into_iter().map(|file| (file.name, file.content));
        match repository.adopt(Offer(own.collect()), now).await {
            // Without valid metadata the mirror waits for an offer.
            Ok(_) | Err(Refusal::Behind | Refusal::Invalid(_)) => Ok(repository),
            Err(Refusal::Internal(error)) => Err(error),
        }
    }

    pub(crate) fn public(&self) -> &Path {
        &self.public
    }

    fn metadata(&self) -> PathBuf {
        self.public.join("metadata")
    }

    fn targets(&self) -> PathBuf {
        self.public.join("targets")
    }

    /// Follows the TUF client workflow against `source`. If everything verifies
    /// and is not older than what is known, publishes it.
    ///
    /// Returns the listed files that are still missing.
    pub(crate) async fn adopt(
        &self,
        source: impl MetadataSource + 'static,
        now: Timestamp,
    ) -> Result<Vec<Target>, Refusal> {
        let _replacing = self.replacing.lock().await;
        let trust = self.trusted_copy()?;
        let fetched = Arc::new(Mutex::default());
        let recorder = Recorder {
            source,
            fetched: Arc::clone(&fetched),
        };
        let mut client = Client::open(trust.path(), recorder, Some(MAX_METADATA_BYTES))?;
        client.refresh(now).await?;
        check_keys(&client.role_keys()).map_err(TufError::Source)?;
        let mut listed = BTreeMap::new();
        for role in client.delegated_roles() {
            for target in client.list(&role, now).await? {
                check_target(&target)?;
                listed.insert(target.stored_path.clone(), target);
            }
        }

        // The client has verified each file it asked for, or it would have failed.
        let fetched = std::mem::take(&mut *lock(&fetched));
        self.publish(fetched)?;
        let missing = listed.values().filter(|target| !self.has(target));
        let missing = missing.cloned().collect();
        *lock(&self.listed) = listed;
        Ok(missing)
    }

    /// Client state made from the published files, which are the only record of
    /// what is known. A client changes its state as it goes, even if it fails
    /// later, so it works on a copy.
    fn trusted_copy(&self) -> io::Result<TempDir> {
        let copy = TempDir::new_in(&self.incoming)?;
        for file in current_metadata(&self.metadata())? {
            fs::write(copy.path().join(file.role_file), file.content)?;
        }
        Ok(copy)
    }

    fn publish(&self, mut files: BTreeMap<String, Vec<u8>>) -> Result<(), Refusal> {
        for name in files.keys() {
            if !is_safe_name(name) {
                return Err(Refusal::Invalid(format!("unexpected name {name:?}")));
            }
        }
        // Clients start from the timestamp, so it must not appear too early.
        let timestamp = files.remove_entry("timestamp.json");
        for (name, content) in files.into_iter().chain(timestamp) {
            write_atomically(&self.metadata().join(name), &content)?;
        }
        Ok(())
    }

    /// The description of a file if the current metadata lists it.
    pub(crate) fn listed(&self, stored_path: &str) -> Option<Target> {
        lock(&self.listed).get(stored_path).cloned()
    }

    pub(crate) fn has(&self, target: &Target) -> bool {
        self.targets().join(&target.stored_path).exists()
    }

    pub(crate) fn receive(&self, target: Target) -> io::Result<Incoming> {
        Ok(Incoming {
            destination: self.targets().join(&target.stored_path),
            file: NamedTempFile::new_in(&self.incoming)?,
            hash: Sha256::new(),
            length: 0,
            target,
        })
    }
}

/// Names come from metadata that signers of a declared repository wrote, but a
/// mirror still must not let them choose a path.
fn check_target(target: &Target) -> Result<(), Refusal> {
    let parts: Vec<_> = target.stored_path.split('/').collect();
    if parts.len() != 2 || !parts.iter().all(|part| is_safe_name(part)) {
        let text = format!("unexpected path {:?}", target.path);
        return Err(Refusal::Invalid(text));
    }
    if target.length > MAX_FILE_BYTES {
        let text = format!("{} is larger than {MAX_FILE_BYTES} bytes", target.path);
        return Err(Refusal::Invalid(text));
    }
    Ok(())
}

/// A file on its way to the mirror, hidden until it is complete and correct.
pub(crate) struct Incoming {
    target: Target,
    destination: PathBuf,
    file: NamedTempFile,
    hash: Sha256,
    length: u64,
}

impl Incoming {
    pub(crate) fn finish(self) -> Result<(), Refusal> {
        if self.length != self.target.length || self.hash.finalize()[..] != self.target.sha256 {
            let text = "the file differs from its signed description";
            return Err(Refusal::Invalid(text.to_owned()));
        }
        let directory = self.destination.parent().expect("it is inside `targets`");
        if !directory.exists() {
            fs::create_dir_all(directory)?;
            sync_directory(directory.parent().expect("it is inside `targets`"))?;
        }
        Ok(persist(self.file, &self.destination)?)
    }
}

impl Write for Incoming {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() as u64 > self.target.length - self.length {
            let text = "the file is longer than its signed description says";
            return Err(io::Error::new(io::ErrorKind::InvalidData, text));
        }
        let written = self.file.write(data)?;
        self.hash.update(&data[..written]);
        self.length += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl From<TufError> for Refusal {
    fn from(error: TufError) -> Self {
        match error {
            TufError::Source(SourceStatus::Behind) => Self::Behind,
            TufError::Store(error) => Self::Internal(error),
            other => Self::Invalid(other.to_string()),
        }
    }
}

/// Metadata files that somebody sent, by name.
pub(crate) struct Offer(pub(crate) BTreeMap<String, Vec<u8>>);

impl MetadataSource for Offer {
    async fn metadata(&self, name: &str, limit: u64) -> Result<Option<Vec<u8>>, FetchError> {
        let content = self.0.get(name);
        if content.is_some_and(|content| content.len() as u64 > limit) {
            return Err(FetchError::TooLarge(limit));
        }
        Ok(content.cloned())
    }
}

/// Keeps the exact bytes of what a client read.
struct Recorder<S> {
    source: S,
    fetched: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
}

impl<S: MetadataSource> MetadataSource for Recorder<S> {
    async fn metadata(&self, name: &str, limit: u64) -> Result<Option<Vec<u8>>, FetchError> {
        let content = self.source.metadata(name, limit).await?;
        if let Some(content) = &content {
            lock(&self.fetched).insert(name.to_owned(), content.clone());
        }
        Ok(content)
    }
}

/// The guarded maps are replaced or extended in one step, so a panic elsewhere
/// cannot leave them half changed.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
