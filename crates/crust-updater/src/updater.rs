use std::fmt;
use std::fs::TryLockError;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use fs_err as fs;
use jiff::Timestamp;
use semver::Version;
use sha2::{Digest, Sha256};
use url::Url;

use crate::error::{Error, SourceStatus};
use crate::files::write_atomically;
use crate::install::{Installation, Installed};
use crate::profile::{CHANNELS, check_keys};
use crate::release::Release;
use crate::source::Source;
use crate::tuf::{Client, MAX_METADATA_BYTES, TufError};

/// Identifies a repository by the hash of its first root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RepoId([u8; 32]);

impl RepoId {
    #[must_use]
    pub fn of(first_root: &[u8]) -> Self {
        Self(Sha256::digest(first_root).into())
    }
}

impl fmt::Display for RepoId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

impl FromStr for RepoId {
    type Err = hex::FromHexError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let mut bytes = [0; 32];
        hex::decode_to_slice(text, &mut bytes)?;
        Ok(Self(bytes))
    }
}

/// What the sources offer, after verification.
#[derive(Debug)]
pub struct Report {
    pub sources: Vec<(Url, SourceStatus)>,
    /// Releases for this platform, newest first.
    pub releases: Vec<Release>,
    /// Channels whose metadata was refused, with the reason. A fault in one
    /// channel does not affect the others.
    pub rejected_channels: Vec<(String, String)>,
}

/// Works in one installation directory, which it keeps locked.
#[derive(Debug)]
pub struct Updater {
    root: PathBuf,
    sources: Vec<Url>,
    platform: String,
    stall_timeout: Option<Duration>,
    _lock: fs::File,
}

impl Updater {
    /// Prepares an installation directory that trusts the repository `repo_id`.
    ///
    /// Nothing can vouch for the first root cryptographically, so the operator
    /// supplies its identifier from an independent place.
    pub fn init(root: &Path, trusted_root: &[u8], repo_id: &RepoId) -> Result<(), Error> {
        let actual = RepoId::of(trusted_root);
        if actual != *repo_id {
            return Err(Error::RepoIdMismatch {
                expected: *repo_id,
                actual,
            });
        }
        fs::create_dir_all(root)?;
        let _lock = lock(root)?;
        if first_root_path(root).exists() {
            return Err(Error::AlreadyInitialized(root.to_owned()));
        }
        Client::init(&metadata_dir(root), trusted_root).map_err(|error| match error {
            TufError::Source(status) => Error::InvalidRoot(status.to_string()),
            TufError::Store(error) => Error::Io(error),
        })?;
        // Written last: its presence means that the directory is ready.
        write_atomically(&first_root_path(root), trusted_root)?;
        Ok(())
    }

    /// Opens an initialized directory. Sources are tried in the given order.
    pub fn open(root: &Path, sources: Vec<Url>) -> Result<Self, Error> {
        if !first_root_path(root).exists() {
            return Err(Error::NotInitialized(root.to_owned()));
        }
        Ok(Self {
            root: root.to_owned(),
            sources,
            platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
            stall_timeout: None,
            _lock: lock(root)?,
        })
    }

    /// Looks for releases of another platform than the one this runs on.
    #[must_use]
    pub fn platform(mut self, platform: &str) -> Self {
        platform.clone_into(&mut self.platform);
        self
    }

    /// Gives up on a source that sends nothing for this long.
    #[must_use]
    pub fn stall_timeout(mut self, limit: Duration) -> Self {
        self.stall_timeout = Some(limit);
        self
    }

    pub fn repo_id(&self) -> Result<RepoId, Error> {
        Ok(RepoId::of(&fs::read(first_root_path(&self.root))?))
    }

    pub fn installed(&self) -> Result<Option<Version>, Error> {
        self.installation().active()
    }

    /// Asks every source for metadata and reports what the freshest one offers.
    pub async fn check(&self, now: Timestamp) -> Result<Report, Error> {
        let mut statuses = Vec::new();
        let mut clients: Vec<(usize, u64, Client)> = Vec::new();
        for (index, url) in self.sources.iter().enumerate() {
            let status = match self.refresh_from(url, now).await {
                Ok((version, client)) => {
                    clients.push((index, version, client));
                    SourceStatus::Current
                }
                Err(TufError::Source(status)) => status,
                Err(TufError::Store(error)) => return Err(error.into()),
            };
            statuses.push((url.clone(), status));
        }

        // A source may have been current only until a later one was asked.
        let Some(newest) = clients.iter().map(|(_, version, _)| *version).max() else {
            return Err(Error::NoCurrentSource(statuses));
        };
        clients.retain(|(index, version, _)| {
            let current = *version == newest;
            if !current {
                statuses[*index].1 = SourceStatus::Behind;
            }
            current
        });

        let mut report = Report {
            sources: statuses,
            releases: Vec::new(),
            rejected_channels: Vec::new(),
        };
        for channel in CHANNELS {
            match self.list_channel(channel, &mut clients, now).await? {
                Ok(releases) => report.releases.extend(releases),
                Err(reason) => report.rejected_channels.push((channel.to_owned(), reason)),
            }
        }
        // Stable sort: of two equal versions the preferred channel stays first.
        report.releases.sort_by(|a, b| b.version.cmp(&a.version));
        Ok(report)
    }

    /// Installs `wanted`, or the newest release if no version is given.
    pub async fn install(
        &self,
        wanted: Option<&Version>,
        now: Timestamp,
    ) -> Result<Installed, Error> {
        let report = self.check(now).await?;
        let release = report
            .releases
            .iter()
            .find(|release| wanted.is_none_or(|version| release.version == *version))
            .ok_or_else(|| Error::NotOffered(wanted.cloned()))?;
        let version = &release.version;
        if let Some(installed) = self.installed()? {
            if installed == *version {
                return Ok(Installed::AlreadyCurrent(installed));
            }
            if installed > *version {
                return Err(Error::Downgrade {
                    installed,
                    requested: version.clone(),
                });
            }
        }

        // Any source may hold the file, even one whose metadata is not current.
        let (current, others): (Vec<_>, Vec<_>) = report
            .sources
            .iter()
            .partition(|(_, status)| *status == SourceStatus::Current);
        let installation = self.installation();
        let mut attempts = Vec::new();
        for (url, _) in current.into_iter().chain(others) {
            let result = match self.source(url) {
                Ok(source) => installation.download(&source, &release.target).await,
                Err(reason) => Err(reason),
            };
            match result {
                Ok(file) => {
                    installation.activate(version, file)?;
                    return Ok(Installed::New(version.clone()));
                }
                Err(reason) => attempts.push((url.clone(), reason)),
            }
        }
        Err(Error::Download {
            version: version.clone(),
            attempts,
        })
    }

    async fn refresh_from(&self, url: &Url, now: Timestamp) -> Result<(u64, Client), TufError> {
        let source = self
            .source(url)
            .map_err(|reason| TufError::Source(SourceStatus::Unreachable(reason)))?;
        let mut client = Client::open(&metadata_dir(&self.root), source, Some(MAX_METADATA_BYTES))?;
        client.refresh(now).await?;
        check_keys(&client.role_keys()).map_err(TufError::Source)?;
        let version = client.timestamp_version().unwrap_or_default();
        Ok((version, client))
    }

    /// Reads a channel from the first current source that delivers it intact.
    async fn list_channel(
        &self,
        channel: &str,
        clients: &mut [(usize, u64, Client)],
        now: Timestamp,
    ) -> Result<Result<Vec<Release>, String>, Error> {
        let mut reason = String::new();
        for (_, _, client) in clients {
            match client.list(channel, now).await {
                Ok(targets) => {
                    let releases = targets
                        .into_iter()
                        .filter_map(|target| Release::from_target(channel, &self.platform, target));
                    return Ok(Ok(releases.collect()));
                }
                Err(TufError::Source(status)) => reason = status.to_string(),
                Err(TufError::Store(error)) => return Err(error.into()),
            }
        }
        Ok(Err(reason))
    }

    fn source(&self, url: &Url) -> Result<Source, String> {
        let source = Source::new(url).map_err(|error| error.to_string())?;
        Ok(match self.stall_timeout {
            Some(limit) => source.stall_timeout(limit),
            None => source,
        })
    }

    fn installation(&self) -> Installation<'_> {
        Installation { root: &self.root }
    }
}

fn metadata_dir(root: &Path) -> PathBuf {
    root.join("trust/metadata")
}

fn first_root_path(root: &Path) -> PathBuf {
    root.join("trust/first-root.json")
}

fn lock(root: &Path) -> Result<fs::File, Error> {
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("updater.lock"))?;
    match file.file().try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Error::Busy(root.to_owned())),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}
