use std::fmt::{self, Write};
use std::path::PathBuf;

use semver::Version;

use crate::address::Address;
use crate::updater::RepoId;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("the root has RepoID {actual}, expected {expected}")]
    RepoIdMismatch { expected: RepoId, actual: RepoId },

    #[error("{0} is already initialized")]
    AlreadyInitialized(PathBuf),

    #[error("{0} is not initialized with a trusted root")]
    NotInitialized(PathBuf),

    #[error("another updater is working in {0}")]
    Busy(PathBuf),

    #[error("the trusted root is not valid: {0}")]
    InvalidRoot(String),

    /// No source has metadata that is valid, fresh and not older than what was
    /// seen before. The installed version keeps working.
    #[error("no source has current update metadata{}", list(.0))]
    NoCurrentSource(Vec<(Address, SourceStatus)>),

    #[error("no release {}is offered for this platform", .0.as_ref().map_or(String::new(), |version| format!("{version} ")))]
    NotOffered(Option<Version>),

    #[error("version {installed} is installed, going back to {requested} is not allowed")]
    Downgrade {
        installed: Version,
        requested: Version,
    },

    #[error("version {requested} is not secure, at least {minimum} is needed")]
    Insecure {
        requested: Version,
        minimum: Version,
    },

    /// The release exists, but no source delivered its file intact.
    #[error("release {version} exists but could not be downloaded{}", list(.attempts))]
    Download {
        version: Version,
        attempts: Vec<(Address, String)>,
    },

    #[error("version {0} is still on trial")]
    OnTrial(Version),

    #[error("no earlier version is left to go back to")]
    NoPrevious,

    #[error("the service: {0}")]
    Service(String),

    #[error("{0} is damaged")]
    DamagedState(PathBuf),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

fn list<T: fmt::Display>(entries: &[(Address, T)]) -> String {
    let mut text = String::new();
    for (address, detail) in entries {
        write!(text, "\n  {address}: {detail}").expect("writing to a string cannot fail");
    }
    text
}

/// What an update source turned out to offer.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SourceStatus {
    #[error("current")]
    Current,

    /// Its metadata is valid but older than what is already known. Mirrors lag
    /// from time to time, so this is not a sign of an attack.
    #[error("behind other sources")]
    Behind,

    /// Its metadata is current, but it did not deliver a release description
    /// that the metadata lists.
    #[error("incomplete: {0}")]
    Incomplete(String),

    #[error("its metadata has expired")]
    Expired,

    #[error("unreachable: {0}")]
    Unreachable(String),

    #[error("rejected: {0}")]
    Rejected(String),
}
