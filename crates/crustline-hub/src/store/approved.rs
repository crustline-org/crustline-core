//! The list of servers that the owner of a launcher has signed.
//!
//! The operator names the keys of the owner. Anybody can bring a list, but only one
//! with such a signature that is newer than the present one is kept, with the pictures
//! that it names. These stay whether a server names them or not.

use anyhow::{Context, Result};
use crustline_approved::{Approved, Key};
use rusqlite::{Connection, OptionalExtension, params};

use super::Store;
use super::pictures::Reception;

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS approved_list (
    one     INTEGER PRIMARY KEY CHECK (one = 1),
    version INTEGER NOT NULL,
    file    BLOB    NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS approved_pictures (
    hash BLOB PRIMARY KEY
) STRICT, WITHOUT ROWID;
";

pub(super) fn prepare(db: &Connection) -> Result<()> {
    Ok(db.execute_batch(TABLES)?)
}

impl Store {
    /// Who may sign the list. Without a key, this Hub carries none. A list by somebody
    /// who may no longer sign is forgotten.
    pub fn set_approved_keys(&mut self, keys: Vec<Key>) -> Result<()> {
        let list = self.approved_list()?;
        if list.is_some_and(|file| Approved::read(&file, &keys, self.network()).is_err()) {
            let tx = self.db.transaction()?;
            tx.execute_batch("DELETE FROM approved_list; DELETE FROM approved_pictures;")?;
            tx.commit()?;
        }
        self.approved_keys = keys;
        Ok(())
    }

    pub fn carries_approved_list(&self) -> bool {
        !self.approved_keys.is_empty()
    }

    /// The file as it was signed.
    pub fn approved_list(&self) -> Result<Option<Vec<u8>>> {
        let sql = "SELECT file FROM approved_list";
        let file = self.db.query_row(sql, [], |row| row.get(0));
        file.optional().context("cannot read the approved list")
    }

    pub fn take_approved_list(&mut self, file: &[u8]) -> Result<Reception> {
        let Ok(list) = Approved::read(file, &self.approved_keys, self.network()) else {
            return Ok(Reception::Unwanted);
        };
        let tx = self.db.transaction()?;
        let sql = "SELECT version FROM approved_list";
        let known: Option<u64> = tx.query_row(sql, [], |row| row.get(0)).optional()?;
        if known.is_some_and(|known| list.version <= known) {
            return Ok(Reception::Duplicate);
        }
        tx.execute(
            "INSERT OR REPLACE INTO approved_list (one, version, file) VALUES (1, ?1, ?2)",
            params![list.version, list.file()],
        )?;
        tx.execute("DELETE FROM approved_pictures", [])?;
        for hash in list.pictures() {
            tx.execute("INSERT INTO approved_pictures (hash) VALUES (?1)", [hash])?;
        }
        tx.commit()?;
        Ok(Reception::Accepted)
    }
}
