//! Everything a Hub knows, in SQLite.
//!
//! - `accept` decides about records and stores them.
//! - `replicate` serves changes to neighbours and takes in theirs.
//! - `room` limits how much is stored.
//! - `hubs` is the address book of other Hubs.
//! - `approved` keeps the list of servers that the owner of a launcher has signed.
//! - `pictures` keeps the pictures that records name.

mod accept;
mod approved;
mod hubs;
mod pictures;
mod replicate;
mod room;
mod run_file;
mod scope;

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use crustline_approved::Key;
use crustline_core::identity::Identity;
use crustline_core::project;
use crustline_core::record::{Network, Record, SubjectId};
use crustline_core::{Code, DELTA_MS};
use rusqlite::{Connection, OptionalExtension, ToSql, params};

use accept::Admission;
pub use accept::Outcome;
pub use hubs::{KnownHub, MAX_SAMPLE};
pub use pictures::{MAX_PICTURES, PictureDesk, Reception, StoredPicture};
pub use replicate::{Header, HeadsPage, LogPage, MAX_FETCH, MAX_HEADERS, Position};
pub use room::MAX_RECORDS;
use run_file::{Run, RunFile};
pub use scope::Scope;

const SCHEMA: &str = include_str!("schema.sql");
const SCHEMA_VERSION: i64 = 4;
/// Largest sum of record sizes in one page, in bytes.
const PAGE_SIZE: usize = 16 * 1024;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const CLOCK_SAVE_INTERVAL: u64 = 60_000;
/// How long an inception is kept without any delegation, in milliseconds.
const LONE_INCEPTION_LIFETIME: u64 = 3_600_000;
/// How long a change stays in the log, in milliseconds.
const LOG_HORIZON: u64 = 24 * 3_600_000;

/// Generation and time, which order the versions of one record.
type Moment = (u64, u64);

/// The identity records of one subject, as received.
#[derive(Debug, PartialEq, Eq)]
pub struct StoredIdentity {
    pub inception: Vec<u8>,
    pub delegations: Vec<Vec<u8>>,
    pub disputed: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Page {
    pub wires: Vec<Vec<u8>>,
    /// The tag to continue after, if there are more records.
    pub next: Option<Vec<u8>>,
}

/// Everything a client needs to verify one server.
#[derive(Debug, PartialEq, Eq)]
pub struct ListedServer {
    pub inception: Vec<u8>,
    pub delegation: Vec<u8>,
    pub announcement: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CatalogPage {
    pub servers: Vec<ListedServer>,
    /// Where to continue, if there are more servers.
    pub next: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Ok,
    /// Data may have been lost. Ends when this Hub has compared everything with
    /// neighbours that together store all of its games.
    Recovering,
    /// The system clock is behind a time this Hub has already seen.
    ClockSuspect,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Recovering => "recovering",
            Self::ClockSuspect => "clock_suspect",
        }
    }
}

pub struct Store {
    db: Connection,
    admission: Admission,
    run_file: Option<RunFile>,
    run_id: [u8; 16],
    recovering: bool,
    /// The neighbours read completely since the recovery began, and which games
    /// they store.
    compared: HashMap<String, Scope>,
    system_clock: u64,
    t_max: u64,
    saved_t_max: u64,
    max_size: u64,
    max_pictures: u64,
    approved_keys: Vec<Key>,
}

impl Store {
    /// Opens or creates a database. If it is not in the state in which this
    /// Hub left it, the Hub starts in [`State::Recovering`].
    pub fn open(path: &Path, network: Network) -> Result<Self> {
        let db =
            Connection::open(path).with_context(|| format!("cannot open {}", path.display()))?;
        Self::prepare(db, network, Some(RunFile::beside(path)))
    }

    pub fn in_memory(network: Network) -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?, network, None)
    }

    fn prepare(mut db: Connection, network: Network, run_file: Option<RunFile>) -> Result<Self> {
        db.busy_timeout(BUSY_TIMEOUT)?;
        // For `INSERT OR REPLACE`, which otherwise skips the triggers.
        db.pragma_update(None, "recursive_triggers", true)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "FULL")?;
        let last_run = run_file.as_ref().map(RunFile::read).transpose()?.flatten();
        let tx = db.transaction()?;
        let is_new = match tx.pragma_query_value(None, "user_version", |row| row.get(0))? {
            0_i64 => {
                tx.execute_batch(SCHEMA)?;
                tx.execute(
                    "INSERT INTO meta VALUES (?1, 0, ?2, 1, 0, ?3, 0)",
                    params![network.0, random_id()?, random_id()?],
                )?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
                true
            }
            SCHEMA_VERSION => false,
            other => bail!("the database has unknown schema version {other}"),
        };
        tx.execute_batch(room::INDEXES)?;
        hubs::prepare(&tx)?;
        approved::prepare(&tx)?;
        pictures::prepare(&tx)?;
        let (stored, t_max, run_id, is_clean, recovering) = tx.query_row(
            "SELECT network, t_max, run_id, is_clean, recovering FROM meta",
            [],
            |row| {
                let network: [u8; 8] = row.get(0)?;
                let (t_max, run_id): (u64, [u8; 16]) = (row.get(1)?, row.get(2)?);
                Ok((network, t_max, run_id, row.get(3)?, row.get(4)?))
            },
        )?;
        ensure!(
            stored == network.0,
            "the database belongs to another network"
        );
        let is_as_left = match last_run {
            Some(run) => is_clean && run.id == run_id,
            None => is_new || run_file.is_none(),
        };
        let t_max = t_max.max(last_run.map_or(0, |run| run.t_max));
        let run_id = random_id()?;
        tx.execute("UPDATE meta SET run_id = ?1, is_clean = 0", [run_id])?;
        tx.commit()?;

        let mut store = Self {
            admission: Admission {
                network,
                scope: Scope::load(&db)?,
                is_full: false,
            },
            db,
            run_file,
            run_id,
            recovering,
            compared: HashMap::new(),
            system_clock: t_max,
            t_max,
            saved_t_max: t_max,
            max_size: room::MAX_SIZE,
            max_pictures: pictures::MAX_SIZE,
            approved_keys: Vec::new(),
        };
        // It is not known which neighbours an earlier recovery has reached.
        if !is_as_left || recovering {
            store.begin_recovery()?;
        }
        // If the program stops before this line, the next start finds two
        // different run identifiers and recovers.
        store.save_clock()?;
        Ok(store)
    }

    /// Uses another limit for the size of the database without its pictures, in
    /// bytes.
    #[must_use]
    pub fn max_size(mut self, bytes: u64) -> Self {
        self.max_size = bytes;
        self
    }

    /// Uses another limit for the sum of all pictures, in bytes.
    #[must_use]
    pub fn max_pictures(mut self, bytes: u64) -> Self {
        self.max_pictures = bytes;
        self
    }

    /// Saves the state and marks it as complete. Without this, the next start
    /// assumes that the program was interrupted.
    pub fn close(mut self) -> Result<()> {
        self.save_clock()?;
        self.db.execute("UPDATE meta SET is_clean = 1", [])?;
        Ok(())
    }

    /// Forgets how far neighbours were read, and makes them compare
    /// everything with this Hub again. For use after data may have been lost.
    pub fn begin_recovery(&mut self) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute(
            "UPDATE meta SET log_id = ?1, recovering = 1",
            [random_id()?],
        )?;
        tx.execute_batch("DELETE FROM cursors; DELETE FROM deferred;")?;
        tx.commit()?;
        self.recovering = true;
        self.compared.clear();
        Ok(())
    }

    /// Changes which games are stored. Reads all neighbours from the start
    /// afterwards, because records that were outside have been passed over.
    ///
    /// No synchronization may be running: it could save an old cursor.
    pub fn set_scope(&mut self, scope: Scope) -> Result<()> {
        if scope == self.admission.scope {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        scope.save(&tx)?;
        tx.execute_batch("DELETE FROM cursors; DELETE FROM deferred;")?;
        tx.commit()?;
        self.admission.scope = scope;
        self.compared.clear();
        Ok(())
    }

    pub fn scope(&self) -> &Scope {
        &self.admission.scope
    }

    pub fn network(&self) -> Network {
        self.admission.network
    }

    pub fn state(&self, now: u64) -> State {
        if now > self.system_clock + DELTA_MS {
            State::ClockSuspect
        } else if self.recovering {
            State::Recovering
        } else {
            State::Ok
        }
    }

    /// Returns the effective time for a reading of the system clock. It never
    /// goes back, not even after a restart.
    pub fn advance_clock(&mut self, system: u64) -> Result<u64> {
        self.system_clock = system;
        self.t_max = self.t_max.max(system);
        if self.t_max - self.saved_t_max >= CLOCK_SAVE_INTERVAL {
            self.save_clock()?;
        }
        Ok(self.t_max)
    }

    pub fn save_clock(&mut self) -> Result<()> {
        self.db
            .execute("UPDATE meta SET t_max = ?1", [self.t_max])?;
        if let Some(file) = &self.run_file {
            file.write(Run {
                id: self.run_id,
                t_max: self.t_max,
            })?;
        }
        self.saved_t_max = self.t_max;
        Ok(())
    }

    /// Processes records in order. The results are on disk when this returns.
    pub fn publish(&mut self, wires: &[&[u8]], now: u64) -> Result<Vec<Result<Outcome, Code>>> {
        let tx = self.db.transaction()?;
        let results = wires
            .iter()
            .map(|wire| {
                let result = accept::accept(&tx, &self.admission, wire, now)?;
                Ok(result.map_err(|refusal| refusal.code))
            })
            .collect::<Result<_>>()?;
        tx.commit()?;
        self.make_room()?;
        Ok(results)
    }

    pub fn identity(&self, id: SubjectId) -> Result<Option<StoredIdentity>> {
        let Some(inception) = load_inception(&self.db, id)? else {
            return Ok(None);
        };
        let delegations = load_delegations(&self.db, id)?;
        let disputed = build_identity(&inception, &delegations)?.is_disputed();
        Ok(Some(StoredIdentity {
            inception,
            delegations,
            disputed,
        }))
    }

    /// Valid records of one type and subject, ordered by tag.
    pub fn records(
        &self,
        kind: &str,
        subject: SubjectId,
        after: Option<&[u8]>,
        now: u64,
    ) -> Result<Page> {
        let mut query = self.db.prepare_cached(
            "SELECT tag, wire FROM records
             WHERE type = ?1 AND subject = ?2 AND valid_until >= ?3
               AND (?4 IS NULL OR tag > ?4)
             ORDER BY tag",
        )?;
        let mut rows = query.query(params![kind, subject.0, now, after])?;
        let mut page = Page {
            wires: Vec::new(),
            next: None,
        };
        let mut size = 0;
        let mut last_tag = None;
        while let Some(row) = rows.next()? {
            let wire: Vec<u8> = row.get(1)?;
            size += wire.len();
            if size > PAGE_SIZE {
                page.next = last_tag;
                break;
            }
            last_tag = Some(row.get(0)?);
            page.wires.push(wire);
        }
        Ok(page)
    }

    /// Servers with a valid announcement, of all games or of one. A server
    /// that renews its announcement moves to the end, so somebody who reads
    /// all pages may see it twice but does not miss it.
    pub fn servers(&self, game: Option<&str>, after: u64, now: u64) -> Result<CatalogPage> {
        let filter = match game {
            Some(_) => "game = ?3",
            None => "game IS NOT NULL AND ?3 IS NULL",
        };
        self.listed(filter, params![after, now, game])
    }

    /// Valid records of projects, of all games or of one, in pages like those of
    /// [`Self::servers`].
    pub fn projects(&self, game: Option<&str>, after: u64, now: u64) -> Result<CatalogPage> {
        self.listed(
            "own.type = ?4 AND (?3 IS NULL OR own.tag = ?3)",
            params![after, now, game.map(str::as_bytes), project::KIND],
        )
    }

    /// `values` begin with the place to continue after and the time.
    fn listed(&self, filter: &str, values: &[&dyn ToSql]) -> Result<CatalogPage> {
        let mut query = self.db.prepare_cached(&format!(
            "SELECT own.row, inception, delegations.wire, own.wire
             FROM records AS own
             JOIN identities ON id = own.subject
             JOIN delegations USING (subject, slot, generation)
             WHERE own.row > ?1 AND valid_until >= ?2 AND {filter}
             ORDER BY own.row"
        ))?;
        let mut rows = query.query(values)?;
        let mut page = CatalogPage {
            servers: Vec::new(),
            next: None,
        };
        let mut size = 0;
        let mut last = None;
        while let Some(row) = rows.next()? {
            let server = ListedServer {
                inception: row.get(1)?,
                delegation: row.get(2)?,
                announcement: row.get(3)?,
            };
            size += server.inception.len() + server.delegation.len() + server.announcement.len();
            if size > PAGE_SIZE {
                page.next = last;
                break;
            }
            last = Some(row.get(0)?);
            page.servers.push(server);
        }
        Ok(page)
    }

    /// Whether there is proof that a key of the subject contradicted itself.
    pub fn is_equivocated(&self, subject: SubjectId) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM equivocations WHERE subject = ?1)";
        Ok(self.db.query_row(sql, [subject.0], |row| row.get(0))?)
    }

    /// The two records that prove a contradiction, lower hash first.
    pub fn equivocation(
        &self,
        kind: &str,
        subject: SubjectId,
        tag: &[u8],
    ) -> Result<Option<[Vec<u8>; 2]>> {
        let pair = self.db.query_row(
            "SELECT low_wire, high_wire FROM equivocations
             WHERE type = ?1 AND subject = ?2 AND tag = ?3",
            params![kind, subject.0, tag],
            |row| Ok([row.get(0)?, row.get(1)?]),
        );
        Ok(pair.optional()?)
    }

    /// Deletes everything that can no longer affect a decision.
    pub fn purge(&mut self, now: u64) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM records WHERE valid_until < ?1", [now])?;
        for table in ["versions", "equivocations", "delegations"] {
            let sql = format!("DELETE FROM {table} WHERE keep_until < ?1");
            tx.execute(&sql, [now])?;
        }
        pictures::purge(&tx)?;
        tx.execute(
            "DELETE FROM identities WHERE first_seen < ?1
             AND NOT EXISTS (SELECT 1 FROM delegations WHERE subject = identities.id)",
            [now.saturating_sub(LONE_INCEPTION_LIFETIME)],
        )?;
        let oldest = now.saturating_sub(LOG_HORIZON);
        tx.execute(
            "UPDATE meta SET horizon =
             max(horizon, (SELECT coalesce(max(pos), 0) FROM changes WHERE at < ?1))",
            [oldest],
        )?;
        tx.execute("DELETE FROM changes WHERE at < ?1", [oldest])?;
        tx.commit()?;
        Ok(())
    }
}

fn random_id() -> Result<[u8; 16]> {
    let mut id = [0; 16];
    getrandom::fill(&mut id).map_err(|error| anyhow::anyhow!("no random numbers: {error}"))?;
    Ok(id)
}

fn load_inception(db: &Connection, id: SubjectId) -> Result<Option<Vec<u8>>> {
    let mut query = db.prepare_cached("SELECT inception FROM identities WHERE id = ?1")?;
    Ok(query.query_row([id.0], |row| row.get(0)).optional()?)
}

fn load_delegations(db: &Connection, id: SubjectId) -> Result<Vec<Vec<u8>>> {
    let mut query =
        db.prepare_cached("SELECT wire FROM delegations WHERE subject = ?1 ORDER BY slot, hash")?;
    let rows = query.query_map([id.0], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn build_identity(inception: &[u8], delegations: &[Vec<u8>]) -> Result<Identity> {
    let mut identity = Identity::restore(&stored_record(inception)?)?;
    for wire in delegations {
        identity.restore_delegation(&stored_record(wire)?)?;
    }
    Ok(identity)
}

fn stored_record(wire: &[u8]) -> Result<Record> {
    Record::parse(wire).context("the database contains a damaged record")
}
