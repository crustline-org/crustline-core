//! Finds the current metadata files in a repository directory.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use crust_updater::files::read_optional;
use serde::Deserialize;

#[derive(Deserialize)]
struct Signed {
    signed: Pins,
}

#[derive(Deserialize)]
struct Pins {
    meta: BTreeMap<String, Pin>,
}

#[derive(Deserialize)]
struct Pin {
    version: u64,
}

/// One metadata file of a repository.
pub(crate) struct File {
    /// Its name in the repository, such as `3.stable.json`.
    pub(crate) name: String,
    /// The name without a version, under which a client keeps it.
    pub(crate) role_file: String,
    pub(crate) content: Vec<u8>,
}

/// Reads every root and the newest version of all other metadata.
///
/// Only the names inside the files are followed. Nothing is verified here.
pub(crate) fn current_metadata(directory: &Path) -> io::Result<Vec<File>> {
    let mut files = Vec::new();
    for version in 1.. {
        let Some(content) = read_optional(&directory.join(format!("{version}.root.json")))? else {
            break;
        };
        files.push(File {
            name: format!("{version}.root.json"),
            role_file: "root.json".to_owned(),
            content,
        });
    }
    let Some(timestamp) = read_optional(&directory.join("timestamp.json"))? else {
        return Ok(files);
    };
    let mut lists = vec![pins(&timestamp)?];
    files.push(File {
        name: "timestamp.json".to_owned(),
        role_file: "timestamp.json".to_owned(),
        content: timestamp,
    });
    // The timestamp names the snapshot, and the snapshot names the rest.
    while let Some(list) = lists.pop() {
        for (role_file, Pin { version }) in list {
            let name = format!("{version}.{role_file}");
            if !is_safe_name(&name) {
                return Err(io::Error::other(format!("unexpected name {name:?}")));
            }
            let content = fs_err::read(directory.join(&name))?;
            if role_file == "snapshot.json" {
                lists.push(pins(&content)?);
            }
            files.push(File {
                name,
                role_file,
                content,
            });
        }
    }
    Ok(files)
}

fn pins(content: &[u8]) -> io::Result<BTreeMap<String, Pin>> {
    let document: Signed = serde_json::from_slice(content)?;
    Ok(document.signed.meta)
}

/// Whether a name is a plain file name on every system.
pub(crate) fn is_safe_name(name: &str) -> bool {
    let allowed = |byte: u8| byte.is_ascii_alphanumeric() || b"._-".contains(&byte);
    name.bytes().all(allowed) && !name.is_empty() && !name.starts_with('.') && !name.ends_with('.')
}
