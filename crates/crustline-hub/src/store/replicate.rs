//! The change log and the exchange with neighbours.
//!
//! These are the rules of `docs/plan/04-synchronization.md`, section 4.8.

use anyhow::{Result, bail};
use crustline_core::DELTA_MS;
use crustline_core::record::{RecordHash, RecordType, SubjectId};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::accept::{Admission, accept, accept_pair, parse};
use super::scope::Scope;
use super::{Moment, Store, random_id};

/// Most headers in one page.
pub const MAX_HEADERS: usize = 100;
/// Most entries looked at for one page. A reader who asks for few games gets
/// pages with few headers instead of keeping the database busy.
const MAX_SCANNED: usize = 2000;
/// Most hashes in one request for records.
pub const MAX_FETCH: usize = 64;
/// No further answers are added to a response of this size, in bytes.
const FETCH_SIZE: usize = 64 * 1024;
/// Most headers kept for one neighbour. An invented record can claim an
/// identity that nobody knows, so without a limit the list could be flooded.
const MAX_DEFERRED: usize = 1000;
const DELEGATION: &str = "id.delegation";

/// Describes a version of a record. It is only a hint about what to request:
/// nothing in it is trusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub kind: String,
    pub subject: SubjectId,
    pub tag: Vec<u8>,
    pub generation: u64,
    pub ts: u64,
    pub hash: RecordHash,
    /// The record is half of a proof that a key contradicted itself.
    pub evidence: bool,
}

impl Header {
    pub fn is_identity(&self) -> bool {
        self.kind == DELEGATION
    }

    const COLUMNS: &str = "type, subject, tag, generation, ts, hash, evidence";

    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            kind: row.get(0)?,
            subject: SubjectId(row.get(1)?),
            tag: row.get(2)?,
            generation: row.get(3)?,
            ts: row.get(4)?,
            hash: RecordHash(row.get(5)?),
            evidence: row.get(6)?,
        })
    }
}

/// A place in the change log of a Hub.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    /// Identifies one unbroken log. Positions of different logs have nothing
    /// to do with each other.
    pub log_id: [u8; 16],
    pub pos: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogPage {
    /// The time of the Hub that answers.
    pub now: u64,
    /// Where to continue. After a reset, the current end of the log.
    pub position: Position,
    /// The requested position is unknown. The reader has to compare
    /// everything, and continues from `position` afterwards.
    pub reset: bool,
    pub more: bool,
    pub headers: Vec<Header>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadsPage {
    pub now: u64,
    pub headers: Vec<Header>,
    /// Where to continue, if there is more.
    pub next: Option<(u8, u64)>,
}

/// Adds a change to the log and drops the entries it makes superfluous: the
/// previous version, and evidence other than the hashes in `evidence`.
/// Evidence does not replace the current version, which may be newer.
pub(super) fn append_change(
    tx: &Transaction,
    header: &Header,
    evidence: &[RecordHash],
    now: u64,
) -> Result<()> {
    let keep = |index: usize| evidence.get(index).map_or([0; 32], |hash| hash.0);
    tx.prepare_cached(
        "DELETE FROM changes WHERE type = ?1 AND subject = ?2 AND tag = ?3
         AND (hash = ?4 OR (evidence = 0 AND NOT ?7)
              OR (evidence = 1 AND hash NOT IN (?5, ?6)))",
    )?
    .execute(params![
        header.kind,
        header.subject.0,
        header.tag,
        header.hash.0,
        keep(0),
        keep(1),
        header.evidence
    ])?;
    tx.prepare_cached(
        "INSERT INTO changes (type, subject, tag, generation, ts, hash, evidence, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?
    .execute(params![
        header.kind,
        header.subject.0,
        header.tag,
        header.generation,
        header.ts,
        header.hash.0,
        header.evidence,
        now
    ])?;
    Ok(())
}

// Serving neighbours.
impl Store {
    /// Changes after a position, without records of games outside `scope`.
    pub fn log_page(&self, since: Option<Position>, scope: &Scope, now: u64) -> Result<LogPage> {
        let (log_id, horizon): ([u8; 16], u64) =
            self.db
                .query_row("SELECT log_id, horizon FROM meta", [], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?;
        let head = self
            .db
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name = 'changes'",
                [],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0);
        let mut page = LogPage {
            now,
            position: Position { log_id, pos: head },
            reset: true,
            more: false,
            headers: Vec::new(),
        };
        let since = match since {
            Some(since) if since.log_id == log_id && (horizon..=head).contains(&since.pos) => {
                since.pos
            }
            _ => return Ok(page),
        };
        page.reset = false;
        let sql = format!(
            "SELECT {}, pos FROM changes WHERE pos > ?1 ORDER BY pos LIMIT ?2",
            Header::COLUMNS
        );
        let mut query = self.db.prepare_cached(&sql)?;
        let mut rows = query.query(params![since, MAX_SCANNED + 1])?;
        let mut scanned = 0;
        while let Some(row) = rows.next()? {
            if page.headers.len() == MAX_HEADERS || scanned == MAX_SCANNED {
                page.more = true;
                break;
            }
            scanned += 1;
            page.position.pos = row.get(7)?;
            let header = Header::from_row(row)?;
            if scope.contains(&header.kind, &header.tag) {
                page.headers.push(header);
            }
        }
        if !page.more {
            page.position.pos = head;
        }
        Ok(page)
    }

    /// Everything this Hub holds within `scope`, in parts. A change made
    /// meanwhile may be missing, but it is in the log after the position known
    /// before.
    pub fn heads_page(
        &self,
        after: Option<(u8, u64)>,
        scope: &Scope,
        now: u64,
    ) -> Result<HeadsPage> {
        const SECTIONS: [&str; 3] = [
            "SELECT 'id.delegation', subject, CAST(slot AS BLOB), generation, ts, hash,
                    (SELECT count(*) > 1 FROM delegations AS other
                     WHERE other.subject = own.subject AND other.slot = own.slot), row
             FROM delegations AS own WHERE row > ?1 AND keep_until >= ?2 ORDER BY row LIMIT ?3",
            "SELECT type, subject, tag, generation, ts, hash, 0, row
             FROM records WHERE row > ?1 AND valid_until >= ?2 ORDER BY row LIMIT ?3",
            "SELECT type, subject, tag, generation, ts, low_hash, 1, row, high_hash
             FROM equivocations WHERE row > ?1 AND valid_until >= ?2 ORDER BY row LIMIT ?3",
        ];
        const EVIDENCE: u8 = 2;
        let mut page = HeadsPage {
            now,
            headers: Vec::new(),
            next: None,
        };
        let mut scanned = 0;
        let (first, mut after) = after.unwrap_or((0, 0));
        for (section, sql) in (0..).zip(SECTIONS).skip(first.into()) {
            let mut query = self.db.prepare_cached(sql)?;
            let mut rows = query.query(params![after, now, MAX_SCANNED + 1])?;
            while let Some(row) = rows.next()? {
                let width = if section == EVIDENCE { 2 } else { 1 };
                if page.headers.len() + width > MAX_HEADERS || scanned == MAX_SCANNED {
                    page.next = Some((section, after));
                    return Ok(page);
                }
                scanned += 1;
                after = row.get(7)?;
                let header = Header::from_row(row)?;
                if !scope.contains(&header.kind, &header.tag) {
                    continue;
                }
                if section == EVIDENCE {
                    page.headers.push(Header {
                        hash: RecordHash(row.get(8)?),
                        ..header.clone()
                    });
                }
                page.headers.push(header);
            }
            after = 0;
        }
        Ok(page)
    }

    /// Records by hash. Each answer is empty, or one record, or two: a
    /// delegation comes with its inception, and evidence with its other half.
    /// There may be fewer answers than hashes, but at least one.
    pub fn fetch(&self, hashes: &[RecordHash], now: u64) -> Result<Vec<Vec<Vec<u8>>>> {
        let mut answers = Vec::new();
        let mut size = 0;
        for hash in hashes {
            if size >= FETCH_SIZE {
                break;
            }
            let answer = fetch_one(&self.db, hash, now)?;
            size += answer.iter().map(Vec::len).sum::<usize>();
            answers.push(answer);
        }
        Ok(answers)
    }
}

fn fetch_one(db: &Connection, hash: &RecordHash, now: u64) -> Result<Vec<Vec<u8>>> {
    const PAIRS: [&str; 2] = [
        "SELECT inception, wire FROM delegations JOIN identities ON id = subject
         WHERE hash = ?1 AND keep_until >= ?2",
        "SELECT low_wire, high_wire FROM equivocations
         WHERE (low_hash = ?1 OR high_hash = ?1) AND valid_until >= ?2",
    ];
    for sql in PAIRS {
        let mut query = db.prepare_cached(sql)?;
        let pair = query.query_row(params![hash.0, now], |row| {
            Ok(vec![row.get(0)?, row.get(1)?])
        });
        if let Some(pair) = pair.optional()? {
            return Ok(pair);
        }
    }
    let mut query =
        db.prepare_cached("SELECT wire FROM records WHERE hash = ?1 AND valid_until >= ?2")?;
    let record = query.query_row(params![hash.0, now], |row| row.get(0));
    Ok(record.optional()?.into_iter().collect())
}

// Reading neighbours.
impl Store {
    /// Where to continue in the log of a neighbour. `None` if everything has
    /// to be compared.
    pub fn cursor(&self, neighbour: &str) -> Result<Option<Position>> {
        let cursor = self.db.query_row(
            "SELECT log_id, pos FROM cursors WHERE neighbour = ?1",
            [neighbour],
            |row| {
                Ok(Position {
                    log_id: row.get(0)?,
                    pos: row.get(1)?,
                })
            },
        );
        Ok(cursor.optional()?)
    }

    pub fn set_cursor(&mut self, neighbour: &str, position: Position) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO cursors (neighbour, log_id, pos) VALUES (?1, ?2, ?3)",
            params![neighbour, position.log_id, position.pos],
        )?;
        Ok(())
    }

    pub fn is_recovering(&self) -> bool {
        self.recovering
    }

    /// Notes that a neighbour has been read completely, and which games it
    /// stores. Ends [`super::State::Recovering`] if nothing can be missing any
    /// more: a neighbour for other games does not show what was lost.
    pub fn finish_recovery(&mut self, neighbour: &str, scope: Scope) -> Result<()> {
        if !self.recovering {
            return Ok(());
        }
        self.compared.insert(neighbour.to_owned(), scope);
        if Scope::together_cover(self.compared.values(), &self.admission.scope) {
            self.db.execute(
                "UPDATE meta SET recovering = 0, log_id = ?1",
                [random_id()?],
            )?;
            self.recovering = false;
            self.compared.clear();
        }
        Ok(())
    }

    /// Headers of records that this neighbour offered too early.
    pub fn deferred(&self, neighbour: &str) -> Result<Vec<Header>> {
        let sql = format!(
            "SELECT {} FROM deferred WHERE neighbour = ?1",
            Header::COLUMNS
        );
        let mut query = self.db.prepare_cached(&sql)?;
        let headers = query.query_map([neighbour], Header::from_row)?;
        Ok(headers.collect::<rusqlite::Result<_>>()?)
    }

    /// Selects the headers whose records are worth requesting.
    pub fn select_wanted(&mut self, neighbour: &str, headers: Vec<Header>) -> Result<Vec<Header>> {
        let tx = self.db.transaction()?;
        let mut wanted = Vec::new();
        for header in headers {
            let is_inside = self.admission.scope.contains(&header.kind, &header.tag);
            if is_inside && is_wanted(&tx, &header)? {
                wanted.push(header);
            } else {
                forget_deferred(&tx, neighbour, &header)?;
            }
        }
        tx.commit()?;
        Ok(wanted)
    }

    /// Takes in the answers to [`Store::fetch`] of a neighbour. Every record
    /// goes through the same checks as one received from its author.
    ///
    /// Returns `false` if a record was refused only for now and there is no
    /// room to remember it. The cursor must not move past such a record.
    pub fn take_answers(
        &mut self,
        neighbour: &str,
        answers: &[(Header, Vec<Vec<u8>>)],
        now: u64,
    ) -> Result<bool> {
        let tx = self.db.transaction()?;
        let mut is_complete = true;
        for (header, wires) in answers {
            let may_change = take_answer(&tx, &self.admission, wires, now)?;
            forget_deferred(&tx, neighbour, header)?;
            // Between Hubs whose clocks are within the tolerance, no honest
            // record is further ahead than this.
            let latest = now + 2 * DELTA_MS;
            let is_plausible =
                header.ts <= latest && header.generation.saturating_mul(1000) <= latest;
            if may_change && is_plausible {
                is_complete &= defer(&tx, neighbour, header)?;
            }
        }
        tx.commit()?;
        self.make_room()?;
        Ok(is_complete)
    }
}

/// Returns whether the records were refused only for now.
fn take_answer(
    tx: &Transaction,
    admission: &Admission,
    wires: &[Vec<u8>],
    now: u64,
) -> Result<bool> {
    let verdict = match wires {
        [] => return Ok(false),
        [wire] => accept(tx, admission, wire, now)?,
        [first, second] => {
            let is_inception = parse(admission.network, first)
                .is_ok_and(|record| record.record_type() == RecordType::Inception);
            if is_inception {
                // A refusal shows in the result of the second record.
                let _ = accept(tx, admission, first, now)?;
                accept(tx, admission, second, now)?
            } else {
                accept_pair(tx, admission, [first, second], now)?
            }
        }
        _ => bail!("the neighbour sent more records than requested"),
    };
    Ok(verdict.is_err_and(|refusal| refusal.may_change))
}

fn is_wanted(tx: &Transaction, header: &Header) -> Result<bool> {
    if header.is_identity() {
        is_wanted_delegation(tx, header)
    } else {
        is_wanted_version(tx, header)
    }
}

fn is_wanted_delegation(tx: &Transaction, header: &Header) -> Result<bool> {
    let Ok(slot) = std::str::from_utf8(&header.tag) else {
        return Ok(false);
    };
    let mut query = tx.prepare_cached(
        "SELECT generation, hash FROM delegations
         WHERE subject = ?1 AND slot = ?2 ORDER BY hash",
    )?;
    let known = query
        .query_map(params![header.subject.0, slot], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<rusqlite::Result<Vec<(u64, [u8; 32])>>>()?;
    let Some(&(generation, _)) = known.first() else {
        return Ok(true);
    };
    if header.generation != generation {
        return Ok(header.generation > generation);
    }
    let hash = header.hash.0;
    let is_known = known.iter().any(|(_, known)| *known == hash);
    let is_too_high = known.len() == 2 && hash > known[1].1;
    Ok(!is_known && !is_too_high)
}

fn is_wanted_version(tx: &Transaction, header: &Header) -> Result<bool> {
    let key = params![header.kind, header.subject.0, header.tag];
    let moment = (header.generation, header.ts);
    let hash = header.hash.0;
    let pair: Option<(Moment, [u8; 32], [u8; 32])> = tx
        .prepare_cached(
            "SELECT generation, ts, low_hash, high_hash FROM equivocations
             WHERE type = ?1 AND subject = ?2 AND tag = ?3",
        )?
        .query_row(key, |row| {
            Ok(((row.get(0)?, row.get(1)?), row.get(2)?, row.get(3)?))
        })
        .optional()?;
    let greatest: Option<(Moment, [u8; 32])> = tx
        .prepare_cached(
            "SELECT generation, ts, hash FROM versions
             WHERE type = ?1 AND subject = ?2 AND tag = ?3",
        )?
        .query_row(key, |row| Ok(((row.get(0)?, row.get(1)?), row.get(2)?)))
        .optional()?;
    let Some((known, known_hash)) = greatest else {
        return Ok(true);
    };
    if moment > known {
        return Ok(true);
    }
    if let Some((proven, low, high)) = pair {
        if hash == low || hash == high {
            return Ok(false);
        }
        if moment == proven {
            return Ok(hash < high);
        }
        if moment < proven {
            return Ok(false);
        }
    }
    if moment == known {
        return Ok(hash != known_hash || !is_stored(tx, header)?);
    }
    // Older than the current version, so only worth it as evidence.
    Ok(header.evidence)
}

fn is_stored(tx: &Transaction, header: &Header) -> Result<bool> {
    let mut query = tx.prepare_cached("SELECT EXISTS (SELECT 1 FROM records WHERE hash = ?1)")?;
    Ok(query.query_row([header.hash.0], |row| row.get(0))?)
}

fn forget_deferred(tx: &Transaction, neighbour: &str, header: &Header) -> Result<()> {
    tx.prepare_cached("DELETE FROM deferred WHERE neighbour = ?1 AND hash = ?2")?
        .execute(params![neighbour, header.hash.0])?;
    Ok(())
}

/// Returns whether there was room for the header.
fn defer(tx: &Transaction, neighbour: &str, header: &Header) -> Result<bool> {
    let added = tx
        .prepare_cached(
            "INSERT INTO deferred
         (neighbour, type, subject, tag, generation, ts, hash, evidence)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8
         WHERE (SELECT count(*) FROM deferred WHERE neighbour = ?1) < ?9",
        )?
        .execute(params![
            neighbour,
            header.kind,
            header.subject.0,
            header.tag,
            header.generation,
            header.ts,
            header.hash.0,
            header.evidence,
            MAX_DEFERRED
        ])?;
    Ok(added == 1)
}
