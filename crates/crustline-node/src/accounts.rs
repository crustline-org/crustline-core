//! Which players have been here before, and who may not come back.

use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, Row, params};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS accounts (
    player    BLOB    PRIMARY KEY,  -- public key of the player for this server
    first_seen INTEGER NOT NULL,    -- Unix milliseconds
    last_seen  INTEGER NOT NULL,
    nickname   TEXT                 -- the latest one that the player chose
) STRICT, WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS accounts_by_visit ON accounts (last_seen);
-- Bans are never deleted, so that the history stays complete.
CREATE TABLE IF NOT EXISTS bans (
    id      INTEGER PRIMARY KEY,
    player  BLOB    NOT NULL,
    reason  TEXT    NOT NULL,
    created INTEGER NOT NULL,
    expires INTEGER,                -- NULL: does not end by itself
    lifted  INTEGER                 -- NULL: not lifted
) STRICT;
CREATE INDEX IF NOT EXISTS bans_by_player ON bans (player);
";

pub struct Accounts(Connection);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignIn {
    New,
    Known,
    Banned(Ban),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ban {
    pub player: [u8; 32],
    pub reason: String,
    pub created: u64,
    /// `None` if it does not end by itself.
    pub expires: Option<u64>,
    /// When the owner ended it early or replaced it with another ban.
    pub lifted: Option<u64>,
}

impl Ban {
    pub fn is_active(&self, now: u64) -> bool {
        self.lifted.is_none() && self.expires.is_none_or(|expires| expires > now)
    }

    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            player: row.get("player")?,
            reason: row.get("reason")?,
            created: row.get("created")?,
            expires: row.get("expires")?,
            lifted: row.get("lifted")?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub player: [u8; 32],
    /// Chosen by the player, so others can have the same.
    pub nickname: Option<String>,
    pub first_seen: u64,
    pub last_seen: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Totals {
    pub players: u64,
    pub active_bans: u64,
}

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
        // Earlier versions did not know nicknames.
        if !db.column_exists(None, "accounts", "nickname")? {
            db.execute_batch("ALTER TABLE accounts ADD COLUMN nickname TEXT")?;
        }
        Ok(Self(db))
    }

    /// Records the visit, unless the player is banned. Without a nickname, the
    /// earlier one stays.
    pub fn sign_in(
        &mut self,
        player: &[u8; 32],
        nickname: Option<&str>,
        now: u64,
    ) -> Result<SignIn> {
        let tx = self.0.transaction()?;
        if let Some(ban) = active_ban(&tx, player, now)? {
            return Ok(SignIn::Banned(ban));
        }
        let known = tx.execute(
            "UPDATE accounts SET last_seen = ?2, nickname = coalesce(?3, nickname)
             WHERE player = ?1",
            params![player, now, nickname],
        )?;
        if known == 0 {
            tx.execute(
                "INSERT INTO accounts (player, first_seen, last_seen, nickname)
                 VALUES (?1, ?2, ?2, ?3)",
                params![player, now, nickname],
            )?;
        }
        tx.commit()?;
        Ok(if known == 0 {
            SignIn::New
        } else {
            SignIn::Known
        })
    }

    /// Bans a player, instead of an earlier ban if there is one. Returns
    /// whether the player is known here.
    pub fn ban(
        &mut self,
        player: &[u8; 32],
        reason: &str,
        expires: Option<u64>,
        now: u64,
    ) -> Result<bool> {
        let tx = self.0.transaction()?;
        let is_known = tx
            .prepare_cached("SELECT 1 FROM accounts WHERE player = ?1")?
            .exists([player])?;
        if !is_known {
            return Ok(false);
        }
        lift(&tx, player, now)?;
        tx.execute(
            "INSERT INTO bans (player, reason, created, expires) VALUES (?1, ?2, ?3, ?4)",
            params![player, reason, now, expires],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Returns whether there was a ban to lift.
    pub fn lift_ban(&mut self, player: &[u8; 32], now: u64) -> Result<bool> {
        lift(&self.0, player, now)
    }

    pub fn active_ban(&self, player: &[u8; 32], now: u64) -> Result<Option<Ban>> {
        active_ban(&self.0, player, now)
    }

    /// Players with a key that begins with this text or a nickname that contains
    /// it, the latest visitor first.
    pub fn players(&self, text: &str, limit: usize, offset: usize) -> Result<Vec<Account>> {
        let mut query = self.0.prepare_cached(
            "SELECT player, nickname, first_seen, last_seen FROM accounts
             WHERE substr(lower(hex(player)), 1, length(?1)) = lower(?1)
                OR instr(lower(nickname), lower(?1)) > 0
             ORDER BY last_seen DESC, player LIMIT ?2 OFFSET ?3",
        )?;
        let accounts = query.query_map(params![text, limit, offset], |row| {
            Ok(Account {
                player: row.get(0)?,
                nickname: row.get(1)?,
                first_seen: row.get(2)?,
                last_seen: row.get(3)?,
            })
        })?;
        Ok(accounts.collect::<Result<_, _>>()?)
    }

    /// All bans, also those that have ended, the latest first.
    pub fn bans(&self, limit: usize, offset: usize) -> Result<Vec<Ban>> {
        let mut query = self
            .0
            .prepare_cached("SELECT * FROM bans ORDER BY id DESC LIMIT ?1 OFFSET ?2")?;
        let bans = query.query_map(params![limit, offset], Ban::read)?;
        Ok(bans.collect::<Result<_, _>>()?)
    }

    pub fn totals(&self, now: u64) -> Result<Totals> {
        let totals = self.0.query_row(
            "SELECT (SELECT count(*) FROM accounts),
                    (SELECT count(*) FROM bans
                     WHERE lifted IS NULL AND (expires IS NULL OR expires > ?1))",
            [now],
            |row| {
                Ok(Totals {
                    players: row.get(0)?,
                    active_bans: row.get(1)?,
                })
            },
        )?;
        Ok(totals)
    }
}

fn active_ban(db: &Connection, player: &[u8; 32], now: u64) -> Result<Option<Ban>> {
    let ban = db
        .prepare_cached(
            "SELECT * FROM bans WHERE player = ?1 AND lifted IS NULL
             AND (expires IS NULL OR expires > ?2)",
        )?
        .query_row(params![player, now], Ban::read)
        .optional()?;
    Ok(ban)
}

/// A ban that has ended by itself keeps its history as it is.
fn lift(db: &Connection, player: &[u8; 32], now: u64) -> Result<bool> {
    let lifted = db.execute(
        "UPDATE bans SET lifted = ?2 WHERE player = ?1 AND lifted IS NULL
         AND (expires IS NULL OR expires > ?2)",
        params![player, now],
    )?;
    Ok(lifted > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALICE: [u8; 32] = [0xaa; 32];
    const BOB: [u8; 32] = [0xbb; 32];

    fn with_players() -> Accounts {
        let mut accounts = Accounts::in_memory().unwrap();
        assert_eq!(accounts.sign_in(&ALICE, None, 1).unwrap(), SignIn::New);
        assert_eq!(accounts.sign_in(&BOB, None, 2).unwrap(), SignIn::New);
        accounts
    }

    #[test]
    fn a_banned_player_stays_out_until_the_ban_ends() {
        let mut accounts = with_players();
        assert!(accounts.ban(&ALICE, "spam", Some(100), 10).unwrap());
        let SignIn::Banned(ban) = accounts.sign_in(&ALICE, None, 99).unwrap() else {
            panic!("the player came in");
        };
        assert_eq!((ban.reason.as_str(), ban.expires), ("spam", Some(100)));
        assert_eq!(accounts.sign_in(&BOB, None, 99).unwrap(), SignIn::Known);
        assert_eq!(accounts.sign_in(&ALICE, None, 100).unwrap(), SignIn::Known);
        assert!(!accounts.lift_ban(&ALICE, 101).unwrap());
        assert_eq!(accounts.bans(10, 0).unwrap()[0].lifted, None);
    }

    #[test]
    fn a_refused_visit_is_not_recorded() {
        let mut accounts = with_players();
        accounts.ban(&ALICE, "", None, 10).unwrap();
        accounts.sign_in(&ALICE, None, 50).unwrap();
        assert_eq!(accounts.players("aa", 10, 0).unwrap()[0].last_seen, 1);
    }

    #[test]
    fn a_new_ban_replaces_the_old_one_and_both_stay_in_the_history() {
        let mut accounts = with_players();
        accounts.ban(&ALICE, "first", None, 10).unwrap();
        accounts.ban(&ALICE, "second", None, 20).unwrap();
        assert_eq!(accounts.totals(21).unwrap().active_bans, 1);
        assert!(accounts.lift_ban(&ALICE, 30).unwrap());
        assert_eq!(accounts.active_ban(&ALICE, 31).unwrap(), None);
        let history = accounts.bans(10, 0).unwrap();
        let history: Vec<_> = history
            .iter()
            .map(|ban| (ban.reason.as_str(), ban.lifted))
            .collect();
        assert_eq!(history, [("second", Some(30)), ("first", Some(20))]);
    }

    #[test]
    fn only_known_players_can_be_banned() {
        let mut accounts = with_players();
        assert!(!accounts.ban(&[1; 32], "", None, 10).unwrap());
        assert_eq!(accounts.bans(10, 0).unwrap(), []);
    }

    #[test]
    fn a_database_without_nicknames_is_extended() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE accounts (player BLOB PRIMARY KEY, first_seen INTEGER NOT NULL,
             last_seen INTEGER NOT NULL) STRICT, WITHOUT ROWID;
             INSERT INTO accounts VALUES (zeroblob(32), 1, 1);",
        )
        .unwrap();
        let mut accounts = Accounts::prepare(db).unwrap();
        let known = accounts.sign_in(&[0; 32], Some("Zero"), 2).unwrap();
        assert_eq!(known, SignIn::Known);
        assert_eq!(accounts.players("zer", 10, 0).unwrap()[0].first_seen, 1);
        accounts.sign_in(&[0; 32], None, 3).unwrap();
        let account = accounts.players("", 10, 0).unwrap().remove(0);
        assert_eq!(account.nickname.as_deref(), Some("Zero"));
    }

    #[test]
    fn players_are_found_by_the_start_of_their_key() {
        let accounts = with_players();
        let find = |prefix| -> Vec<_> {
            let found = accounts.players(prefix, 10, 0).unwrap();
            found.iter().map(|account| account.player).collect()
        };
        assert_eq!(find(""), [BOB, ALICE]);
        assert_eq!(find("AAa"), [ALICE]);
        assert!(find("ab").is_empty());
        assert_eq!(accounts.players("", 1, 1).unwrap()[0].player, ALICE);
    }
}
