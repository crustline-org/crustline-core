//! Downloading a release file and switching to it.
//!
//! ```text
//! <root>/releases/<version>/crustd   one directory per version, never modified
//! <root>/state/active                the version to run
//! <root>/state/min-secure-version    the highest minimum any release declared
//! ```

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use fs_err as fs;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use crate::error::Error;
use crate::files::{persist, read_optional, sync_directory, write_atomically};
use crate::release::COMPONENT;
use crate::source::{FetchError, Source};
use crate::tuf::Target;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Installed {
    New(Version),
    AlreadyCurrent(Version),
}

#[derive(Serialize, Deserialize)]
struct Recorded {
    version: Version,
}

pub(crate) struct Installation<'a> {
    pub(crate) root: &'a Path,
}

impl Installation<'_> {
    fn releases(&self) -> PathBuf {
        self.root.join("releases")
    }

    pub(crate) fn active(&self) -> Result<Option<Version>, Error> {
        self.recorded("active")
    }

    pub(crate) fn min_secure_version(&self) -> Result<Option<Version>, Error> {
        self.recorded("min-secure-version")
    }

    /// Remembers `minimum` unless a higher one is known. It never goes down, so a
    /// source cannot undo it by withholding the release that declared it.
    pub(crate) fn raise_min_secure_version(&self, minimum: &Version) -> Result<(), Error> {
        if self
            .min_secure_version()?
            .is_none_or(|known| known < *minimum)
        {
            self.record("min-secure-version", minimum)?;
        }
        Ok(())
    }

    fn recorded(&self, name: &str) -> Result<Option<Version>, Error> {
        let path = self.root.join("state").join(name);
        let Some(content) = read_optional(&path)? else {
            return Ok(None);
        };
        match serde_json::from_slice::<Recorded>(&content) {
            Ok(recorded) => Ok(Some(recorded.version)),
            Err(_) => Err(Error::DamagedState(path)),
        }
    }

    fn record(&self, name: &str, version: &Version) -> io::Result<()> {
        let recorded = Recorded {
            version: version.clone(),
        };
        write_atomically(
            &self.root.join("state").join(name),
            &serde_json::to_vec(&recorded)?,
        )
    }

    /// Downloads a file to disk. It is returned only if its length and hash match.
    pub(crate) async fn download(
        &self,
        source: &Source,
        target: &Target,
    ) -> Result<NamedTempFile, String> {
        let releases = self.releases();
        fs::create_dir_all(&releases).map_err(|error| error.to_string())?;
        let mut file = NamedTempFile::new_in(&releases).map_err(|error| error.to_string())?;
        fetch_verified(source, target, file.as_file_mut()).await?;
        Ok(file)
    }

    /// Puts a verified file in place, then makes its version the active one.
    pub(crate) fn activate(&self, version: &Version, file: NamedTempFile) -> io::Result<()> {
        let releases = self.releases();
        make_executable(&file)?;
        let prepared = tempfile::Builder::new()
            .prefix(".new-")
            .tempdir_in(&releases)?;
        persist(file, &prepared.path().join(program_name()))?;
        make_readable(prepared.path())?;

        let destination = releases.join(version.to_string());
        if destination.exists() {
            // Left by an interrupted installation. The active version is older.
            fs::remove_dir_all(&destination)?;
        }
        fs::rename(prepared.keep(), &destination)?;
        sync_directory(&releases)?;

        self.record("active", version)
    }
}

/// The version to run and its program, or `None` if nothing is installed.
///
/// Needs only to read, so that the account of the service can call it.
pub fn active_program(root: &Path) -> Result<Option<(Version, PathBuf)>, Error> {
    let installation = Installation { root };
    let Some(version) = installation.active()? else {
        return Ok(None);
    };
    let directory = installation.releases().join(version.to_string());
    Ok(Some((version, directory.join(program_name()))))
}

fn program_name() -> String {
    format!("{COMPONENT}{}", std::env::consts::EXE_SUFFIX)
}

/// Streams a file into `output` and checks it against its verified description.
pub async fn fetch_verified(
    source: &Source,
    target: &Target,
    output: &mut impl Write,
) -> Result<(), String> {
    let mut hash = Sha256::new();
    let mut length = 0;
    let found = source
        .target(&target.stored_path, target.length, |chunk| {
            hash.update(chunk);
            length += chunk.len() as u64;
            output.write_all(chunk)
        })
        .await
        .map_err(|error: FetchError| error.to_string())?;
    if !found {
        return Err("the file is missing".to_owned());
    }
    if length != target.length || hash.finalize().as_slice() != target.sha256 {
        return Err("the file differs from its signed description".to_owned());
    }
    Ok(())
}

#[cfg(unix)]
fn make_executable(file: &NamedTempFile) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let permissions = std::fs::Permissions::from_mode(0o755);
    file.as_file().set_permissions(permissions)
}

#[cfg(unix)]
fn make_readable(directory: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(directory, std::fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_: &NamedTempFile) -> io::Result<()> {
    Ok(())
}

#[cfg(not(unix))]
fn make_readable(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_minimum_secure_version_never_goes_down() {
        let directory = tempfile::tempdir().unwrap();
        let installation = Installation {
            root: directory.path(),
        };
        for minimum in ["1.2.0", "1.1.0"] {
            let minimum = minimum.parse().unwrap();
            installation.raise_min_secure_version(&minimum).unwrap();
        }
        let known = installation.min_secure_version().unwrap();
        assert_eq!(known, Some(Version::new(1, 2, 0)));
    }
}
