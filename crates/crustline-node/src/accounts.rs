//! Which players have been here before, and who may not come back.

use std::path::Path;

use anyhow::{Context, Result};
use crustline_net::door::SessionId;
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::door::Admission;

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
-- Which computers a player came from. A device is the keyed hash of the
-- endorsement key of its TPM chip, never the key itself.
CREATE TABLE IF NOT EXISTS devices (
    device     BLOB    NOT NULL,
    player     BLOB    NOT NULL,
    first_seen INTEGER NOT NULL,
    last_seen  INTEGER NOT NULL,
    PRIMARY KEY (device, player)
) STRICT, WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS devices_by_player ON devices (player);
-- The computers a ban reaches. Unlike a ban of a player, this always ends:
-- computers change hands.
CREATE TABLE IF NOT EXISTS device_bans (
    ban     INTEGER NOT NULL REFERENCES bans (id),
    device  BLOB    NOT NULL,
    expires INTEGER NOT NULL,
    lifted  INTEGER,                -- NULL: not lifted
    PRIMARY KEY (ban, device)
) STRICT, WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS device_bans_by_device ON device_bans (device);
-- Login keys of chips that passed the device check, by the name of the key.
CREATE TABLE IF NOT EXISTS device_keys (
    name      BLOB    PRIMARY KEY,
    device    BLOB    NOT NULL,
    login_key BLOB    NOT NULL,     -- public area of the key
    enrolled  INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
-- Who may pass the door at the moment. The keys are for one visit.
CREATE TABLE IF NOT EXISTS door_sessions (
    session  BLOB    PRIMARY KEY,
    player   BLOB    NOT NULL,
    key      BLOB    NOT NULL,
    admitted INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS door_sessions_by_player ON door_sessions (player);
-- How often the node has opened the door. One row.
CREATE TABLE IF NOT EXISTS door_starts (
    id    INTEGER PRIMARY KEY CHECK (id = 0),
    count INTEGER NOT NULL
) STRICT;
-- What the node has to keep to itself.
CREATE TABLE IF NOT EXISTS secrets (
    name  TEXT PRIMARY KEY,
    value BLOB NOT NULL
) STRICT, WITHOUT ROWID;
";

const DAY: u64 = 24 * 60 * 60 * 1000;

/// How far a ban of a player reaches to the computers the player used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceRule {
    /// A computer counts if the player came from it at most this long ago,
    /// in milliseconds.
    pub recent: u64,
    /// The longest a computer stays banned, in milliseconds, however long
    /// the ban of the player is.
    pub longest: u64,
}

impl Default for DeviceRule {
    fn default() -> Self {
        Self {
            recent: 30 * DAY,
            longest: 365 * DAY,
        }
    }
}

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
        self.sign_in_from(player, None, nickname, now)
    }

    /// As [`Self::sign_in`], from a computer that passed the device check.
    /// A ban that reaches the computer keeps out every player on it, whatever
    /// key they come with; the ban returned is that of the banned player.
    pub fn sign_in_from(
        &mut self,
        player: &[u8; 32],
        device: Option<&[u8; 32]>,
        nickname: Option<&str>,
        now: u64,
    ) -> Result<SignIn> {
        let tx = self.0.transaction()?;
        if let Some(ban) = active_ban(&tx, player, now)? {
            return Ok(SignIn::Banned(ban));
        }
        if let Some(device) = device {
            if let Some(ban) = active_device_ban(&tx, device, now)? {
                return Ok(SignIn::Banned(ban));
            }
            tx.execute(
                "INSERT INTO devices (device, player, first_seen, last_seen)
                 VALUES (?1, ?2, ?3, ?3)
                 ON CONFLICT (device, player) DO UPDATE SET last_seen = ?3",
                params![device, player, now],
            )?;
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
    ///
    /// With a rule for devices, the ban also reaches the computers the player
    /// came from lately, for as long as the ban lasts but no longer than the
    /// rule allows.
    pub fn ban(
        &mut self,
        player: &[u8; 32],
        reason: &str,
        expires: Option<u64>,
        devices: Option<DeviceRule>,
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
        if let Some(rule) = devices {
            let longest = now.saturating_add(rule.longest);
            tx.execute(
                "INSERT INTO device_bans (ban, device, expires)
                 SELECT ?1, device, ?2 FROM devices WHERE player = ?3 AND last_seen >= ?4",
                params![
                    tx.last_insert_rowid(),
                    expires.map_or(longest, |expires| expires.min(longest)),
                    player,
                    now.saturating_sub(rule.recent),
                ],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// The number of this start of the door and who may still pass it. The
    /// number is never given twice, see [`Sealer::new`].
    ///
    /// [`Sealer::new`]: crustline_net::door::Sealer::new
    pub fn start_door(&mut self, now: u64) -> Result<(u32, Vec<Admission>)> {
        let tx = self.0.transaction()?;
        let start = tx.query_row(
            "INSERT INTO door_starts (id, count) VALUES (0, 1)
             ON CONFLICT (id) DO UPDATE SET count = count + 1 RETURNING count",
            [],
            |row| row.get(0),
        )?;
        let admitted = tx
            .prepare("SELECT session, player, key FROM door_sessions ORDER BY admitted, session")?
            .query_map([], |row| {
                Ok(Admission {
                    session: row.get(0)?,
                    player: row.get(1)?,
                    key: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut allowed = Vec::new();
        for admission in admitted {
            if active_ban(&tx, &admission.player, now)?.is_none() {
                allowed.push(admission);
            }
        }
        tx.commit()?;
        Ok((start, allowed))
    }

    pub fn admit(&mut self, admission: &Admission, now: u64) -> Result<()> {
        self.0.execute(
            "INSERT INTO door_sessions (session, player, key, admitted) VALUES (?1, ?2, ?3, ?4)",
            params![admission.session, admission.player, admission.key, now],
        )?;
        Ok(())
    }

    /// They may not pass the door any more.
    pub fn end_sessions(&mut self, sessions: &[SessionId]) -> Result<()> {
        if sessions.is_empty() {
            return Ok(());
        }
        let tx = self.0.transaction()?;
        for session in sessions {
            tx.prepare_cached("DELETE FROM door_sessions WHERE session = ?1")?
                .execute([session])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The secret with which this server names computers. `fresh` becomes
    /// the secret if there is none yet. Without it, the names in this store
    /// mean nothing, and with another one, no computer is recognised.
    pub fn device_salt(&mut self, fresh: [u8; 32]) -> Result<[u8; 32]> {
        self.0.execute(
            "INSERT OR IGNORE INTO secrets (name, value) VALUES ('device_salt', ?1)",
            [fresh],
        )?;
        let salt = self.0.query_row(
            "SELECT value FROM secrets WHERE name = 'device_salt'",
            [],
            |row| row.get(0),
        )?;
        Ok(salt)
    }

    /// Remembers the login key of a chip that passed the device check.
    pub fn enroll_device(
        &mut self,
        name: &[u8],
        device: &[u8; 32],
        login_key: &[u8],
        now: u64,
    ) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO device_keys (name, device, login_key, enrolled)
             VALUES (?1, ?2, ?3, ?4)",
            params![name, device, login_key, now],
        )?;
        Ok(())
    }

    /// The computer and the public area of an enrolled login key.
    pub fn device_key(&self, name: &[u8]) -> Result<Option<([u8; 32], Vec<u8>)>> {
        let key = self
            .0
            .prepare_cached("SELECT device, login_key FROM device_keys WHERE name = ?1")?
            .query_row([name], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        Ok(key)
    }

    /// Lets one computer back in without ending the ban of the player: for
    /// the next owner of a second-hand computer. Returns whether a ban
    /// reached it.
    pub fn lift_device_ban(&mut self, device: &[u8; 32], now: u64) -> Result<bool> {
        let lifted = self.0.execute(
            "UPDATE device_bans SET lifted = ?2
             WHERE device = ?1 AND lifted IS NULL AND expires > ?2",
            params![device, now],
        )?;
        Ok(lifted > 0)
    }

    /// The ban that keeps this computer out, if there is one.
    pub fn active_device_ban(&self, device: &[u8; 32], now: u64) -> Result<Option<Ban>> {
        active_device_ban(&self.0, device, now)
    }

    /// Returns whether there was a ban to lift.
    pub fn lift_ban(&mut self, player: &[u8; 32], now: u64) -> Result<bool> {
        lift(&self.0, player, now)
    }

    pub fn active_ban(&self, player: &[u8; 32], now: u64) -> Result<Option<Ban>> {
        active_ban(&self.0, player, now)
    }

    /// Everybody who is banned now, the earliest ban first.
    pub fn all_active_bans(&self, now: u64) -> Result<Vec<Ban>> {
        let mut query = self.0.prepare_cached(
            "SELECT * FROM bans WHERE lifted IS NULL AND (expires IS NULL OR expires > ?1)
             ORDER BY id",
        )?;
        let bans = query.query_map([now], Ban::read)?;
        Ok(bans.collect::<Result<_, _>>()?)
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

    /// How this player was called last.
    pub fn nickname(&self, player: &[u8; 32]) -> Result<Option<String>> {
        let mut query = self
            .0
            .prepare_cached("SELECT nickname FROM accounts WHERE player = ?1")?;
        Ok(query
            .query_row([player], |row| row.get(0))
            .optional()?
            .flatten())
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

/// A computer is kept out while the ban of the player is active and its own,
/// shorter term has not ended.
fn active_device_ban(db: &Connection, device: &[u8; 32], now: u64) -> Result<Option<Ban>> {
    let ban = db
        .prepare_cached(
            "SELECT bans.* FROM device_bans JOIN bans ON bans.id = device_bans.ban
             WHERE device_bans.device = ?1 AND device_bans.lifted IS NULL
             AND device_bans.expires > ?2 AND bans.lifted IS NULL
             AND (bans.expires IS NULL OR bans.expires > ?2)
             ORDER BY bans.id DESC LIMIT 1",
        )?
        .query_row(params![device, now], Ban::read)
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
        assert!(accounts.ban(&ALICE, "spam", Some(100), None, 10).unwrap());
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
        accounts.ban(&ALICE, "", None, None, 10).unwrap();
        accounts.sign_in(&ALICE, None, 50).unwrap();
        assert_eq!(accounts.players("aa", 10, 0).unwrap()[0].last_seen, 1);
    }

    #[test]
    fn a_new_ban_replaces_the_old_one_and_both_stay_in_the_history() {
        let mut accounts = with_players();
        accounts.ban(&ALICE, "first", None, None, 10).unwrap();
        accounts.ban(&ALICE, "second", None, None, 20).unwrap();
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
        assert!(!accounts.ban(&[1; 32], "", None, None, 10).unwrap());
        assert_eq!(accounts.bans(10, 0).unwrap(), []);
    }

    const LAPTOP: [u8; 32] = [0x11; 32];
    const DESKTOP: [u8; 32] = [0x22; 32];
    const RULE: DeviceRule = DeviceRule {
        recent: 1_000,
        longest: 5_000,
    };

    fn is_banned(sign_in: &SignIn) -> bool {
        matches!(sign_in, SignIn::Banned(_))
    }

    #[test]
    fn a_new_key_on_a_banned_computer_stays_out() {
        let mut accounts = Accounts::in_memory().unwrap();
        accounts
            .sign_in_from(&ALICE, Some(&LAPTOP), None, 1)
            .unwrap();
        accounts.ban(&ALICE, "cheat", None, Some(RULE), 10).unwrap();

        let SignIn::Banned(ban) = accounts
            .sign_in_from(&BOB, Some(&LAPTOP), None, 20)
            .unwrap()
        else {
            panic!("the new key came in");
        };
        assert_eq!((ban.player, ban.reason.as_str()), (ALICE, "cheat"));
        // The refused visit left no trace of the new key.
        assert_eq!(accounts.players("bb", 10, 0).unwrap(), []);
        // Another computer is not touched, and neither is a server that does
        // not check devices.
        assert_eq!(
            accounts
                .sign_in_from(&BOB, Some(&DESKTOP), None, 21)
                .unwrap(),
            SignIn::New
        );
        assert_eq!(accounts.sign_in(&BOB, None, 22).unwrap(), SignIn::Known);
    }

    #[test]
    fn a_ban_without_a_rule_for_devices_reaches_only_the_player() {
        let mut accounts = Accounts::in_memory().unwrap();
        accounts
            .sign_in_from(&ALICE, Some(&LAPTOP), None, 1)
            .unwrap();
        accounts.ban(&ALICE, "", None, None, 10).unwrap();
        assert!(is_banned(
            &accounts
                .sign_in_from(&ALICE, Some(&LAPTOP), None, 20)
                .unwrap()
        ));
        assert_eq!(
            accounts
                .sign_in_from(&BOB, Some(&LAPTOP), None, 20)
                .unwrap(),
            SignIn::New
        );
    }

    #[test]
    fn a_computer_is_banned_for_a_limited_time_even_if_the_player_is_not() {
        let mut accounts = Accounts::in_memory().unwrap();
        accounts
            .sign_in_from(&ALICE, Some(&LAPTOP), None, 1)
            .unwrap();
        accounts.ban(&ALICE, "", None, Some(RULE), 10).unwrap();
        // The rule allows 5000 from the moment of the ban.
        assert!(is_banned(
            &accounts
                .sign_in_from(&BOB, Some(&LAPTOP), None, 5_009)
                .unwrap()
        ));
        assert_eq!(
            accounts
                .sign_in_from(&BOB, Some(&LAPTOP), None, 5_010)
                .unwrap(),
            SignIn::New
        );
        assert!(is_banned(
            &accounts
                .sign_in_from(&ALICE, Some(&LAPTOP), None, 9_999)
                .unwrap()
        ));
    }

    #[test]
    fn a_computer_comes_back_when_a_shorter_ban_of_the_player_ends() {
        let mut accounts = Accounts::in_memory().unwrap();
        accounts
            .sign_in_from(&ALICE, Some(&LAPTOP), None, 1)
            .unwrap();
        accounts.ban(&ALICE, "", Some(100), Some(RULE), 10).unwrap();
        assert!(is_banned(
            &accounts
                .sign_in_from(&BOB, Some(&LAPTOP), None, 99)
                .unwrap()
        ));
        assert_eq!(
            accounts
                .sign_in_from(&BOB, Some(&LAPTOP), None, 100)
                .unwrap(),
            SignIn::New
        );
    }

    #[test]
    fn only_computers_used_lately_are_banned() {
        let mut accounts = Accounts::in_memory().unwrap();
        accounts
            .sign_in_from(&ALICE, Some(&DESKTOP), None, 1)
            .unwrap();
        accounts
            .sign_in_from(&ALICE, Some(&LAPTOP), None, 2_000)
            .unwrap();
        // The desktop was last used 2499 ago, and the rule looks back 1000.
        accounts.ban(&ALICE, "", None, Some(RULE), 2_500).unwrap();
        assert!(is_banned(
            &accounts
                .sign_in_from(&BOB, Some(&LAPTOP), None, 2_600)
                .unwrap()
        ));
        assert_eq!(
            accounts
                .sign_in_from(&BOB, Some(&DESKTOP), None, 2_600)
                .unwrap(),
            SignIn::New
        );
    }

    #[test]
    fn lifting_the_ban_of_the_player_frees_the_computers() {
        let mut accounts = Accounts::in_memory().unwrap();
        accounts
            .sign_in_from(&ALICE, Some(&LAPTOP), None, 1)
            .unwrap();
        accounts.ban(&ALICE, "", None, Some(RULE), 10).unwrap();
        assert!(accounts.lift_ban(&ALICE, 20).unwrap());
        assert_eq!(accounts.active_device_ban(&LAPTOP, 21).unwrap(), None);
        assert_eq!(
            accounts
                .sign_in_from(&BOB, Some(&LAPTOP), None, 21)
                .unwrap(),
            SignIn::New
        );
    }

    #[test]
    fn one_computer_can_be_let_back_in_while_the_player_stays_banned() {
        let mut accounts = Accounts::in_memory().unwrap();
        accounts
            .sign_in_from(&ALICE, Some(&LAPTOP), None, 1)
            .unwrap();
        accounts
            .sign_in_from(&ALICE, Some(&DESKTOP), None, 2)
            .unwrap();
        accounts.ban(&ALICE, "", None, Some(RULE), 10).unwrap();

        assert!(accounts.lift_device_ban(&LAPTOP, 20).unwrap());
        assert!(!accounts.lift_device_ban(&LAPTOP, 21).unwrap());
        // The next owner of the laptop plays; the banned player does not.
        assert_eq!(
            accounts
                .sign_in_from(&BOB, Some(&LAPTOP), None, 22)
                .unwrap(),
            SignIn::New
        );
        assert!(is_banned(
            &accounts
                .sign_in_from(&ALICE, Some(&LAPTOP), None, 23)
                .unwrap()
        ));
        assert!(is_banned(
            &accounts
                .sign_in_from(&BOB, Some(&DESKTOP), None, 24)
                .unwrap()
        ));
    }

    #[test]
    fn a_new_ban_of_the_player_bans_the_computers_anew() {
        let mut accounts = Accounts::in_memory().unwrap();
        accounts
            .sign_in_from(&ALICE, Some(&LAPTOP), None, 1)
            .unwrap();
        accounts.ban(&ALICE, "first", None, Some(RULE), 10).unwrap();
        accounts
            .ban(&ALICE, "second", None, Some(RULE), 500)
            .unwrap();
        let ban = accounts.active_device_ban(&LAPTOP, 501).unwrap().unwrap();
        assert_eq!(ban.reason, "second");
        // Counted from the second ban.
        assert!(
            accounts
                .active_device_ban(&LAPTOP, 5_499)
                .unwrap()
                .is_some()
        );
        assert_eq!(accounts.active_device_ban(&LAPTOP, 5_500).unwrap(), None);
    }

    #[test]
    fn the_secret_for_naming_computers_is_chosen_once() {
        let mut accounts = Accounts::in_memory().unwrap();
        assert_eq!(accounts.device_salt([1; 32]).unwrap(), [1; 32]);
        assert_eq!(accounts.device_salt([2; 32]).unwrap(), [1; 32]);
    }

    #[test]
    fn an_enrolled_login_key_is_found_by_its_name() {
        let mut accounts = Accounts::in_memory().unwrap();
        assert_eq!(accounts.device_key(b"name").unwrap(), None);
        accounts
            .enroll_device(b"name", &LAPTOP, b"public", 5)
            .unwrap();
        let found = accounts.device_key(b"name").unwrap();
        assert_eq!(found, Some((LAPTOP, b"public".to_vec())));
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
