//! Downloading a release file and switching to it.
//!
//! ```text
//! <root>/releases/<version>/crustd   one directory per version, never modified
//! <root>/state/active.0, active.1    the version to run, and the one before it
//! <root>/state/min-secure-version    the highest minimum any release declared
//! <root>/state/unfit                 versions that did not work here, and why
//! <root>/state/update.journal        a change that is not finished, see `trial`
//! ```
//!
//! The two records take turns. A new one replaces the older of the two, so that
//! an interrupted write never touches the record that is in effect.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use fs_err as fs;
use semver::Version;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use crate::error::Error;
use crate::files::{patiently, persist, read_optional, sync_directory, write_atomically};
use crate::release::COMPONENT;
use crate::source::{FetchError, Source};
use crate::tuf::Target;

const ACTIVE: [&str; 2] = ["active.0", "active.1"];
const MIN_SECURE_VERSION: &str = "min-secure-version";
const UNFIT: &str = "unfit";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Installed {
    New(Version),
    AlreadyCurrent(Version),
}

#[derive(Serialize, Deserialize)]
struct Recorded {
    version: Version,
}

/// One of the two records of the version to run. The higher number counts.
#[derive(Clone, Serialize, Deserialize)]
struct Active {
    number: u64,
    version: Version,
    checksum: String,
}

impl Active {
    fn new(number: u64, version: Version) -> Self {
        let checksum = Self::checksum(number, &version);
        Self {
            number,
            version,
            checksum,
        }
    }

    fn checksum(number: u64, version: &Version) -> String {
        hex::encode(Sha256::digest(format!("{number} {version}")))
    }

    fn is_intact(&self) -> bool {
        self.checksum == Self::checksum(self.number, &self.version)
    }
}

pub(crate) struct Installation<'a> {
    pub(crate) root: &'a Path,
}

impl Installation<'_> {
    fn releases(&self) -> PathBuf {
        self.root.join("releases")
    }

    pub(crate) fn active(&self) -> Result<Option<Version>, Error> {
        Ok(self.records()?.into_iter().next().map(|(_, r)| r.version))
    }

    /// The version that was active before the present one.
    pub(crate) fn previous(&self) -> Result<Option<Version>, Error> {
        Ok(self.records()?.into_iter().nth(1).map(|(_, r)| r.version))
    }

    /// The intact records with their places, the one in effect first. One that is
    /// damaged does no harm, but a guess is never made if no other is left.
    fn records(&self) -> Result<Vec<(usize, Active)>, Error> {
        let mut records = Vec::new();
        let mut damaged = None;
        for (place, name) in ACTIVE.into_iter().enumerate() {
            let path = self.state(name);
            let Some(content) = read_optional(&path)? else {
                continue;
            };
            match serde_json::from_slice::<Active>(&content) {
                Ok(record) if record.is_intact() => records.push((place, record)),
                _ => damaged = Some(path),
            }
        }
        match damaged {
            Some(path) if records.is_empty() => return Err(Error::DamagedState(path)),
            _ => records.sort_by_key(|(_, record)| std::cmp::Reverse(record.number)),
        }
        Ok(records)
    }

    /// Makes an unpacked version the one to run.
    pub(crate) fn activate(&self, version: &Version) -> Result<(), Error> {
        let records = self.records()?;
        let (place, number) = match records.first() {
            Some((place, current)) => (1 - place, current.number + 1),
            None => (0, 1),
        };
        self.write(ACTIVE[place], &Active::new(number, version.clone()))?;
        Ok(())
    }

    /// Versions that did not work here, with the reason.
    pub(crate) fn unfit(&self) -> Result<BTreeMap<Version, String>, Error> {
        Ok(self.read(UNFIT)?.unwrap_or_default())
    }

    /// Remembers why a version does not work here, or forgets it.
    pub(crate) fn set_unfit(&self, version: &Version, reason: Option<&str>) -> Result<(), Error> {
        let mut unfit = self.unfit()?;
        let old = match reason {
            Some(reason) => unfit.insert(version.clone(), reason.to_owned()),
            None => unfit.remove(version),
        };
        if old.as_deref() != reason {
            self.write(UNFIT, &unfit)?;
        }
        Ok(())
    }

    pub(crate) fn min_secure_version(&self) -> Result<Option<Version>, Error> {
        let recorded: Option<Recorded> = self.read(MIN_SECURE_VERSION)?;
        Ok(recorded.map(|recorded| recorded.version))
    }

    /// Remembers `minimum` unless a higher one is known. It never goes down, so a
    /// source cannot undo it by withholding the release that declared it.
    pub(crate) fn raise_min_secure_version(&self, minimum: &Version) -> Result<(), Error> {
        if self
            .min_secure_version()?
            .is_none_or(|known| known < *minimum)
        {
            let version = minimum.clone();
            self.write(MIN_SECURE_VERSION, &Recorded { version })?;
        }
        Ok(())
    }

    pub(crate) fn state(&self, name: &str) -> PathBuf {
        self.root.join("state").join(name)
    }

    pub(crate) fn read<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>, Error> {
        let path = self.state(name);
        let Some(content) = read_optional(&path)? else {
            return Ok(None);
        };
        match serde_json::from_slice(&content) {
            Ok(value) => Ok(Some(value)),
            Err(_) => Err(Error::DamagedState(path)),
        }
    }

    pub(crate) fn write(&self, name: &str, value: &impl Serialize) -> io::Result<()> {
        write_atomically(&self.state(name), &serde_json::to_vec(value)?)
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

    /// Puts a verified file in place without making it the version to run.
    pub(crate) fn unpack(&self, version: &Version, file: NamedTempFile) -> io::Result<()> {
        let releases = self.releases();
        make_executable(&file)?;
        let prepared = tempfile::Builder::new()
            .prefix(".new-")
            .tempdir_in(&releases)?;
        persist(file, &prepared.path().join(program_name()))?;
        make_readable(prepared.path())?;

        let destination = releases.join(version.to_string());
        if destination.exists() {
            // Left by an earlier installation. It is not the active version.
            patiently(|| std::fs::remove_dir_all(&destination))?;
        }
        let prepared = prepared.keep();
        patiently(|| std::fs::rename(&prepared, &destination))?;
        sync_directory(&releases)
    }

    /// Deletes all versions but the active one and the one before it.
    pub(crate) fn remove_old_releases(&self) -> Result<(), Error> {
        let records = self.records()?;
        let kept: Vec<_> = records.iter().map(|(_, r)| r.version.to_string()).collect();
        for entry in fs::read_dir(self.releases())? {
            let entry = entry?;
            let is_kept = kept.iter().any(|kept| entry.file_name() == kept.as_str());
            if !is_kept && entry.file_type()?.is_dir() {
                fs::remove_dir_all(entry.path())?;
            }
        }
        Ok(())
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

/// Whether the installed version is below the highest minimum that any release
/// declared. A node that went back to it runs, but should not for long.
pub fn is_insecure(root: &Path) -> Result<bool, Error> {
    let installation = Installation { root };
    let minimum = installation.min_secure_version()?;
    Ok(minimum.is_some() && installation.active()? < minimum)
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
    #[test]
    fn a_damaged_record_leaves_the_other_in_effect() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let installation = Installation { root };
        let versions = [1, 2, 3].map(|major| Version::new(major, 0, 0));
        for version in &versions {
            installation.activate(version).unwrap();
        }
        assert_eq!(installation.active().unwrap().as_ref(), Some(&versions[2]));
        assert_eq!(installation.previous().unwrap().unwrap(), versions[1]);

        // The third record is in the place of the first.
        let current = root.join("state/active.0");
        let text = fs::read_to_string(&current).unwrap();
        fs::write(&current, text.replace("3.0.0", "4.0.0")).unwrap();
        assert_eq!(installation.active().unwrap().as_ref(), Some(&versions[1]));
        installation.activate(&versions[2]).unwrap();
        assert_eq!(installation.active().unwrap().as_ref(), Some(&versions[2]));
        assert_eq!(installation.previous().unwrap().unwrap(), versions[1]);

        for name in ACTIVE {
            fs::write(root.join("state").join(name), "{").unwrap();
        }
        assert!(installation.active().is_err());
        assert!(installation.activate(&versions[0]).is_err());
    }
}
