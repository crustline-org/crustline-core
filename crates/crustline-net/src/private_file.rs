//! Files with secrets.

use std::io::{self, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

/// How long to wait for another program that has the file open.
const PATIENCE: Duration = Duration::from_secs(5);

/// `ERROR_SHARING_VIOLATION` of Windows.
const IN_USE: i32 = 32;

/// Replaces a file in one step, so that a crash leaves the old or the new
/// contents. Other users of the machine cannot read it. On Windows, the
/// permissions of the directory apply.
///
/// If several programs write at the same time, one of them wins.
pub fn write(path: &Path, contents: &[u8]) -> Result<()> {
    replace(path, contents).with_context(|| format!("cannot write {}", path.display()))
}

fn replace(path: &Path, contents: &[u8]) -> io::Result<()> {
    let directory = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    // Its name is random, and it only opens a file that it creates. So neither
    // another writer nor a link that somebody has put there gets in the way.
    let mut file = tempfile::Builder::new()
        .prefix(".crustline-")
        .tempfile_in(directory)?;
    file.write_all(contents)?;
    file.as_file().sync_all()?;
    let start = Instant::now();
    loop {
        match file.persist(path) {
            Ok(_) => return Ok(()),
            // Windows refuses this while another program has the file open.
            Err(failure)
                if cfg!(windows)
                    && (failure.error.kind() == io::ErrorKind::PermissionDenied
                        || failure.error.raw_os_error() == Some(IN_USE))
                    && start.elapsed() < PATIENCE =>
            {
                file = failure.file;
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(failure) => return Err(failure.error),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn writers_at_the_same_time_do_not_disturb_each_other() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hubs.txt");
        std::thread::scope(|scope| {
            for writer in 0..8 {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..20 {
                        write(path, &[b'0' + writer; 1000]).unwrap();
                    }
                });
            }
        });
        let contents = fs::read(&path).unwrap();
        assert_eq!(contents, [contents[0]; 1000]);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn others_cannot_read_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("key");
        write(&path, b"secret").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_way_is_not_followed() {
        let directory = tempfile::tempdir().unwrap();
        let other = directory.path().join("other");
        fs::write(&other, "untouched").unwrap();
        let path = directory.path().join("key");
        std::os::unix::fs::symlink(&other, &path).unwrap();
        write(&path, b"secret").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"secret");
        assert_eq!(fs::read(&other).unwrap(), b"untouched");
    }
}
