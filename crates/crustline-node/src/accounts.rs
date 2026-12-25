//! Which players have been here before.

use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, params};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS accounts (
    player    BLOB    PRIMARY KEY,  -- public key of the player for this server
    first_seen INTEGER NOT NULL,    -- Unix milliseconds
    last_seen  INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
";

pub struct Accounts(Connection);

impl Accounts {
    pub fn open(path: &Path) -> Result<Self> {
        let db =
            Connection::open(path).with_context(|| format!("cannot open {}", path.display()))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        Self::prepare(db)
    }

    pub fn in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?)
    }

    fn prepare(db: Connection) -> Result<Self> {
        db.execute_batch(SCHEMA)?;
        Ok(Self(db))
    }

    /// Returns whether the player is here for the first time.
    pub fn sign_in(&mut self, player: &[u8; 32], now: u64) -> Result<bool> {
        let tx = self.0.transaction()?;
        let known = tx.execute(
            "UPDATE accounts SET last_seen = ?2 WHERE player = ?1",
            params![player, now],
        )?;
        if known == 0 {
            tx.execute(
                "INSERT INTO accounts VALUES (?1, ?2, ?2)",
                params![player, now],
            )?;
        }
        tx.commit()?;
        Ok(known == 0)
    }
}
