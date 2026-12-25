//! A small file beside the database. It reveals a database that was replaced
//! by an old copy or lost, and keeps the time apart from it.

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub(super) struct RunFile(PathBuf);

#[derive(Clone, Copy)]
pub(super) struct Run {
    pub id: [u8; 16],
    pub t_max: u64,
}

impl RunFile {
    pub(super) fn beside(database: &Path) -> Self {
        let mut path = database.as_os_str().to_owned();
        path.push(".state");
        Self(path.into())
    }

    pub(super) fn read(&self) -> Result<Option<Run>> {
        let text = match fs::read_to_string(&self.0) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", self.0.display()));
            }
        };
        let run = (|| {
            let (id, t_max) = text.trim_end().split_once(' ')?;
            let mut run = Run {
                id: [0; 16],
                t_max: t_max.parse().ok()?,
            };
            hex::decode_to_slice(id, &mut run.id).ok()?;
            Some(run)
        })();
        let run = run.with_context(|| format!("{} is damaged", self.0.display()))?;
        Ok(Some(run))
    }

    /// Replaces the file in one step, so that a crash leaves the old or the
    /// new contents.
    pub(super) fn write(&self, run: Run) -> Result<()> {
        let mut temporary = self.0.clone().into_os_string();
        temporary.push(".new");
        let mut file = File::create(&temporary)?;
        writeln!(file, "{} {}", hex::encode(run.id), run.t_max)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, &self.0)?;
        Ok(())
    }
}
