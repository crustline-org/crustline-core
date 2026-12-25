//! Which games a Hub stores.

use std::collections::BTreeSet;

use anyhow::Result;
use crustline_core::hub_announcement::HubAnnouncement;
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

    /// The scope that a Hub announces.
    pub fn announced(announcement: &HubAnnouncement) -> Self {
        Self::new(announcement.games.iter().flatten().cloned())
    }

    /// Whether a Hub with this scope stores everything that one with the
    /// `other` scope does.
    pub fn covers(&self, other: &Self) -> bool {
        Self::together_cover([self], other)
    }

    /// Like [`Self::covers`], for several Hubs with different scopes.
    pub(super) fn together_cover<'a>(
        scopes: impl IntoIterator<Item = &'a Self> + Clone,
        other: &Self,
    ) -> bool {
        let all = |scope: &Self| scope.0.is_empty();
        let mut games = other.0.iter();
        scopes.clone().into_iter().any(all)
            || (!all(other)
                && games.all(|game| {
                    let mut scopes = scopes.clone().into_iter();
                    scopes.any(|scope| scope.0.contains(game))
                }))
    }

    /// Whether there are games that Hubs with either scope store.
    pub fn overlaps(&self, other: &Self) -> bool {
        self.0.is_empty() || other.0.is_empty() || !self.0.is_disjoint(&other.0)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(games: &[&str]) -> Scope {
        Scope::new(games.iter().map(|game| game.to_string()))
    }

    #[test]
    fn a_scope_without_games_is_everything() {
        let (all, chess, both) = (scope(&[]), scope(&["chess"]), scope(&["chess", "go"]));
        assert!(all.covers(&all) && all.covers(&both) && both.covers(&chess));
        assert!(!both.covers(&all) && !chess.covers(&both));
        assert!(all.overlaps(&chess) && chess.overlaps(&all) && chess.overlaps(&both));
        assert!(!chess.overlaps(&scope(&["go"])));
        assert!(Scope::together_cover([&chess, &scope(&["go"])], &both));
        assert!(!Scope::together_cover([&chess, &both], &all));
        assert!(!Scope::together_cover([], &chess));
    }
}
