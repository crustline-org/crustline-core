//! Files with secrets.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;

use anyhow::{Context, Result};

/// Replaces a file in one step, so that a crash leaves the old or the new
/// contents. Other users of the machine cannot read it.
pub fn write(path: &Path, contents: &[u8]) -> Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".new");
    // Left by a crash, or a link that another program has put there. Following
    // it would overwrite any file when an administrator runs this.
    match fs::remove_file(&temporary) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            return Err(error)
                .with_context(|| format!("cannot replace {}", Path::new(&temporary).display()));
        }
        _ => {}
    }
    let mut file = create(Path::new(&temporary))
        .with_context(|| format!("cannot write beside {}", path.display()))?;
    file.write_all(contents)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)?;
    Ok(())
}

/// On Windows, the permissions of the directory apply.
fn create(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_link_in_the_way_is_not_followed() {
        let directory = tempfile::tempdir().unwrap();
        let other = directory.path().join("other");
        fs::write(&other, "untouched").unwrap();
        let path = directory.path().join("key");
        std::os::unix::fs::symlink(&other, directory.path().join("key.new")).unwrap();
        write(&path, b"secret").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"secret");
        assert_eq!(fs::read(&other).unwrap(), b"untouched");
    }
}
