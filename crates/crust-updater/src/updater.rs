use std::collections::BTreeMap;
use std::fmt;
use std::fs::TryLockError;
use std::io::Seek;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use fs_err as fs;
use jiff::Timestamp;
use semver::Version;
use sha2::{Digest, Sha256};

use crate::address::{Address, Origin};
use crate::error::{Error, SourceStatus};
use crate::files::write_atomically;
use crate::install::{Installation, Installed, fetch_verified};
use crate::profile::{CHANNELS, check_keys};
use crate::release::{
    Description, MAX_DESCRIPTION_BYTES, Release, ReleaseKind, description_path, listed,
};
use crate::source::Source;
use crate::tuf::{Client, MAX_METADATA_BYTES, Target, TufError};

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
    pub sources: Vec<(Address, SourceStatus)>,
    /// Releases for this platform, newest first.
    pub releases: Vec<Release>,
    /// Channels whose metadata was refused, with the reason. A fault in one
    /// channel does not affect the others.
    pub rejected_channels: Vec<(String, String)>,
    /// Releases left out because their description is missing or not understood,
    /// by the path of the description, with the reason.
    pub unusable_releases: Vec<(String, String)>,
}

/// Works in one installation directory, which it keeps locked.
#[derive(Debug)]
pub struct Updater {
    root: PathBuf,
    sources: Vec<Origin>,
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
    pub fn open(root: &Path, sources: Vec<Address>) -> Result<Self, Error> {
        if !first_root_path(root).exists() {
            return Err(Error::NotInitialized(root.to_owned()));
        }
        Ok(Self {
            root: root.to_owned(),
            sources: sources.into_iter().map(Origin::new).collect(),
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

    /// The lowest version that may still be installed, as far as is known.
    pub fn min_secure_version(&self) -> Result<Option<Version>, Error> {
        self.installation().min_secure_version()
    }

    /// The version that was installed before the present one.
    pub fn previous(&self) -> Result<Option<Version>, Error> {
        self.installation().previous()
    }

    /// Versions that did not work here, with the reason.
    pub fn unfit(&self) -> Result<BTreeMap<Version, String>, Error> {
        self.installation().unfit()
    }

    /// Asks every source for metadata and reports what the freshest one offers.
    pub async fn check(&self, now: Timestamp) -> Result<Report, Error> {
        let mut statuses = Vec::new();
        let mut clients: Vec<(usize, u64, Client)> = Vec::new();
        let repository = self.repo_id()?;
        for (index, origin) in self.sources.iter().enumerate() {
            let status = match self.refresh_from(origin, &repository, now).await {
                Ok((version, client)) => {
                    clients.push((index, version, client));
                    SourceStatus::Current
                }
                Err(TufError::Source(status)) => status,
                Err(TufError::Store(error)) => return Err(error.into()),
            };
            statuses.push((origin.address.clone(), status));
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
            unusable_releases: Vec::new(),
        };
        for channel in CHANNELS {
            match self.list_channel(channel, &mut clients, now).await? {
                Ok(targets) => self.read_releases(channel, targets, &mut report).await?,
                Err(reason) => report.rejected_channels.push((channel.to_owned(), reason)),
            }
        }
        // Stable sort: of two equal versions the preferred channel stays first.
        report.releases.sort_by(|a, b| b.version.cmp(&a.version));
        Ok(report)
    }

    /// The releases in a report that can replace the installed version, newest
    /// first. None of them is beyond a mandatory release, which cannot be skipped.
    pub fn candidates<'a>(&self, report: &'a Report) -> Result<Vec<&'a Release>, Error> {
        let installed = self.installed()?;
        let minimum = self.min_secure_version()?;
        let unfit = self.unfit()?;
        let mut candidates: Vec<_> = report
            .releases
            .iter()
            .filter(|release| installed.as_ref().is_none_or(|v| release.version > *v))
            .filter(|release| minimum.as_ref().is_none_or(|v| release.version >= *v))
            .filter(|release| !unfit.contains_key(&release.version))
            .collect();
        let is_mandatory =
            |release: &&Release| matches!(release.kind, ReleaseKind::Mandatory { .. });
        if installed.is_some()
            && let Some(first) = candidates.iter().rposition(is_mandatory)
        {
            candidates.drain(..first);
        }
        Ok(candidates)
    }

    /// Installs `wanted`, or the newest release if no version is given, from what
    /// [`check`](Self::check) found. Nothing watches whether it works; for that,
    /// see [`replace`](Self::replace).
    ///
    /// The caller sees the report first, because a refused channel or an unusable
    /// release can mean that the newest release here is not the newest there is.
    pub async fn install(
        &self,
        report: &Report,
        wanted: Option<&Version>,
    ) -> Result<Installed, Error> {
        let release = report
            .releases
            .iter()
            .find(|release| wanted.is_none_or(|version| release.version == *version))
            .ok_or_else(|| Error::NotOffered(wanted.cloned()))?;
        let result = self.unpack(report, &release.version).await?;
        if let Installed::New(version) = &result {
            self.installation().activate(version)?;
        }
        Ok(result)
    }

    /// Downloads a release and puts its files in place, but does not switch to it.
    pub async fn unpack(&self, report: &Report, version: &Version) -> Result<Installed, Error> {
        let mut releases = report.releases.iter();
        let release = releases
            .find(|release| release.version == *version)
            .ok_or_else(|| Error::NotOffered(Some(version.clone())))?;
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

        if let Some(minimum) = self.min_secure_version()?
            && *version < minimum
        {
            return Err(Error::Insecure {
                requested: version.clone(),
                minimum,
            });
        }

        let installation = self.installation();
        let mut attempts = Vec::new();
        for address in current_first(report) {
            let result = match self.source(address).await {
                Ok(source) => installation.download(&source, &release.target).await,
                Err(reason) => Err(reason),
            };
            match result {
                Ok(file) => {
                    installation.unpack(version, file)?;
                    return Ok(Installed::New(version.clone()));
                }
                Err(reason) => attempts.push((address.clone(), reason)),
            }
        }
        Err(Error::Download {
            version: version.clone(),
            attempts,
        })
    }

    /// Downloads the file of a release to `file` without installing it.
    pub async fn fetch(
        &self,
        report: &Report,
        release: &Release,
        file: &mut std::fs::File,
    ) -> Result<(), Error> {
        let mut attempts = Vec::new();
        for address in current_first(report) {
            file.set_len(0)?;
            file.rewind()?;
            let result = match self.source(address).await {
                Ok(source) => fetch_verified(&source, &release.target, file).await,
                Err(reason) => Err(reason),
            };
            match result {
                Ok(()) => return Ok(file.sync_all()?),
                Err(reason) => attempts.push((address.clone(), reason)),
            }
        }
        Err(Error::Download {
            version: release.version.clone(),
            attempts,
        })
    }

    async fn refresh_from(
        &self,
        origin: &Origin,
        repository: &RepoId,
        now: Timestamp,
    ) -> Result<(u64, Client), TufError> {
        let source = origin.connect(repository).await.map_err(TufError::Source)?;
        let source = self.with_limits(source);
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
    ) -> Result<Result<Vec<Target>, String>, Error> {
        let mut reason = String::new();
        for (_, _, client) in clients {
            match client.list(channel, now).await {
                Ok(targets) => return Ok(Ok(targets)),
                Err(TufError::Source(status)) => reason = status.to_string(),
                Err(TufError::Store(error)) => return Err(error.into()),
            }
        }
        Ok(Err(reason))
    }

    /// Adds the releases of one channel to the report.
    async fn read_releases(
        &self,
        channel: &str,
        targets: Vec<Target>,
        report: &mut Report,
    ) -> Result<(), Error> {
        for (version, files) in listed(channel, &self.platform, targets) {
            let description = match files.description {
                Some(target) => self.fetch_description(&target, &mut report.sources).await,
                None => Err("it has no description".to_owned()),
            };
            let description =
                description.and_then(|content| Description::parse(channel, &version, &content));
            match description {
                Ok(description) => {
                    // Counts even if the release has no file for this platform.
                    if let Some(minimum) = &description.min_secure_version {
                        self.installation().raise_min_secure_version(minimum)?;
                    }
                    report.releases.extend(files.file.map(|target| Release {
                        version,
                        channel: channel.to_owned(),
                        kind: description.kind,
                        target,
                    }));
                }
                Err(reason) => {
                    let path = description_path(channel, &version);
                    report.unusable_releases.push((path, reason));
                }
            }
        }
        Ok(())
    }

    /// Asks the current sources in order. One that fails is marked and from then
    /// on asked last, so that it does not delay every release.
    async fn fetch_description(
        &self,
        target: &Target,
        sources: &mut [(Address, SourceStatus)],
    ) -> Result<Vec<u8>, String> {
        if target.length > MAX_DESCRIPTION_BYTES {
            return Err(format!(
                "its description is larger than {MAX_DESCRIPTION_BYTES} bytes"
            ));
        }
        let (current, incomplete): (Vec<_>, Vec<_>) = sources
            .iter_mut()
            .filter(|(_, status)| {
                matches!(status, SourceStatus::Current | SourceStatus::Incomplete(_))
            })
            .partition(|(_, status)| *status == SourceStatus::Current);
        for (address, status) in current.into_iter().chain(incomplete) {
            let mut content = Vec::new();
            let result = match self.source(address).await {
                Ok(source) => fetch_verified(&source, target, &mut content).await,
                Err(reason) => Err(reason),
            };
            match result {
                Ok(()) => return Ok(content),
                Err(reason) => {
                    *status = SourceStatus::Incomplete(format!("{}: {reason}", target.path));
                }
            }
        }
        Err("no source delivers its description".to_owned())
    }

    /// The source at an address from a report, with the connection that was made
    /// for the report if it is still there.
    async fn source(&self, address: &Address) -> Result<Source, String> {
        let origin = self
            .sources
            .iter()
            .find(|origin| origin.address == *address);
        let origin = origin.ok_or("it is not a source of this updater")?;
        let repository = self.repo_id().map_err(|error| error.to_string())?;
        let source = origin.source(&repository).await;
        source
            .map(|source| self.with_limits(source))
            .map_err(|status| status.to_string())
    }

    fn with_limits(&self, source: Source) -> Source {
        match self.stall_timeout {
            Some(limit) => source.stall_timeout(limit),
            None => source,
        }
    }

    pub(crate) fn installation(&self) -> Installation<'_> {
        Installation { root: &self.root }
    }
}

/// The sources in the order in which to ask for a file. Any of them may hold it,
/// even one whose metadata is not current.
fn current_first(report: &Report) -> impl Iterator<Item = &Address> {
    let (current, others): (Vec<_>, Vec<_>) = report
        .sources
        .iter()
        .partition(|(_, status)| *status == SourceStatus::Current);
    current
        .into_iter()
        .chain(others)
        .map(|(address, _)| address)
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
