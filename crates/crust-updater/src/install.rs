//! Downloading a release file and switching to it.
//!
//! ```text
//! <root>/releases/<version>/crustd   one directory per version, never modified
//! <root>/state/active                the version to run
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
struct Active {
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
        let path = self.root.join("state/active");
        let Some(content) = read_optional(&path)? else {
            return Ok(None);
        };
        match serde_json::from_slice::<Active>(&content) {
            Ok(active) => Ok(Some(active.version)),
            Err(_) => Err(Error::DamagedState(path)),
        }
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
        let name = format!("{COMPONENT}{}", std::env::consts::EXE_SUFFIX);
        persist(file, &prepared.path().join(name))?;
        make_readable(prepared.path())?;

        let destination = releases.join(version.to_string());
        if destination.exists() {
            // Left by an interrupted installation. The active version is older.
            fs::remove_dir_all(&destination)?;
        }
        fs::rename(prepared.keep(), &destination)?;
        sync_directory(&releases)?;

        let active = Active {
            version: version.clone(),
        };
        write_atomically(
            &self.root.join("state/active"),
            &serde_json::to_vec(&active)?,
        )
    }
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
#[expect(clippy::unnecessary_wraps, reason = "same signature as on Unix")]
fn make_executable(_: &NamedTempFile) -> io::Result<()> {
    Ok(())
}

#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps, reason = "same signature as on Unix")]
fn make_readable(_: &Path) -> io::Result<()> {
    Ok(())
}
