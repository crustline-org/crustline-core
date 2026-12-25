//! File operations that survive a crash halfway through.

use std::io::{self, Write};
use std::path::Path;

use fs_err as fs;
use tempfile::NamedTempFile;

/// Replaces `path` so that a reader sees either the old or the new content.
/// Every user of the machine may read the file.
pub fn write_atomically(path: &Path, content: &[u8]) -> io::Result<()> {
    let directory = path.parent().expect("a file path has a parent");
    fs::create_dir_all(directory)?;
    let mut file = readable_by_all().tempfile_in(directory)?;
    file.write_all(content)?;
    #[cfg(test)]
    crate::crash::point();
    persist(file, path)?;
    #[cfg(test)]
    crate::crash::point();
    Ok(())
}

/// Deletes a file for good.
pub fn remove(path: &Path) -> io::Result<()> {
    fs::remove_file(path)?;
    #[cfg(test)]
    crate::crash::point();
    sync_directory(path.parent().expect("a file path has a parent"))
}

#[cfg(unix)]
fn readable_by_all() -> tempfile::Builder<'static, 'static> {
    use std::os::unix::fs::PermissionsExt;
    let mut builder = tempfile::Builder::new();
    builder.permissions(std::fs::Permissions::from_mode(0o644));
    builder
}

#[cfg(not(unix))]
fn readable_by_all() -> tempfile::Builder<'static, 'static> {
    tempfile::Builder::new()
}

/// Flushes a temporary file to disk and moves it to `path`.
pub fn persist(file: NamedTempFile, path: &Path) -> io::Result<()> {
    file.as_file().sync_all()?;
    file.persist(path)?;
    sync_directory(path.parent().expect("a file path has a parent"))
}

/// Makes renames inside a directory durable. Windows has no equivalent call.
pub fn sync_directory(directory: &Path) -> io::Result<()> {
    if cfg!(unix) {
        fs::File::open(directory)?.sync_all()?;
    }
    Ok(())
}

/// Reads a file, or returns `None` if it does not exist.
pub fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(content) => Ok(Some(content)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[test]
    fn a_file_can_be_replaced_while_others_read_it() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("file");
        write_atomically(&path, b"0").unwrap();
        let is_done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    while !is_done.load(Ordering::Relaxed) {
                        assert!(read_optional(&path).unwrap().is_some());
                    }
                });
            }
            let results: Vec<_> = (0..200)
                .map(|number| write_atomically(&path, number.to_string().as_bytes()))
                .collect();
            is_done.store(true, Ordering::Relaxed);
            for result in results {
                result.unwrap();
            }
        });
    }
}
