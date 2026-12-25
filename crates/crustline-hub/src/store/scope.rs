//! Which games a Hub stores.

use std::collections::BTreeSet;

use anyhow::Result;
use rusqlite::{Connection, params};

/// Types whose tag names the game.
const TYPES_WITH_GAME: [&str; 2] = ["server.announce", "server.profile"];

/// The games whose records a Hub stores. Records without a game and identity
/// records are always stored: a Hub that ignored the replacement of a key
/// would hide it from its neighbours.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scope(BTreeSet<Vec<u8>>);

impl Scope {
    /// Without any game, the scope is everything.
    pub fn new(games: impl IntoIterator<Item = String>) -> Self {
        Self(games.into_iter().map(String::into_bytes).collect())
    }

    /// `None` if records of all games are stored.
    pub fn games(&self) -> Option<impl Iterator<Item = &[u8]>> {
        (!self.0.is_empty()).then(|| self.0.iter().map(Vec::as_slice))
    }

    pub(super) fn contains(&self, kind: &str, tag: &[u8]) -> bool {
        self.0.is_empty() || !TYPES_WITH_GAME.contains(&kind) || self.0.contains(tag)
    }

    pub(super) fn load(db: &Connection) -> Result<Self> {
        let mut query = db.prepare("SELECT game FROM scope")?;
        let games = query.query_map([], |row| row.get(0))?;
        Ok(Self(games.collect::<rusqlite::Result<_>>()?))
    }

    /// Replaces the scope in the database and deletes what is outside.
    pub(super) fn save(&self, db: &Connection) -> Result<()> {
        db.execute("DELETE FROM scope", [])?;
        for game in &self.0 {
            db.execute("INSERT INTO scope (game) VALUES (?1)", [game])?;
        }
        if self.0.is_empty() {
            return Ok(());
        }
        let [first, second] = TYPES_WITH_GAME;
        // `versions` stays, so that no older version can return later.
        for table in ["records", "equivocations", "changes"] {
            let sql = format!(
                "DELETE FROM {table}
                 WHERE type IN (?1, ?2) AND tag NOT IN (SELECT game FROM scope)"
            );
            db.execute(&sql, params![first, second])?;
        }
        Ok(())
    }
}
