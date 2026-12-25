//! Record acceptance on top of SQLite.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use crustline_core::identity::{Applied, D_MAX, Identity};
use crustline_core::record::{
    Network, Record, RecordHash, RecordType, Signer, SubjectId, max_lifetime,
};
use crustline_core::{Code, DELTA_MS};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

const SCHEMA: &str = include_str!("schema.sql");
const SCHEMA_VERSION: i64 = 1;
/// Largest sum of record sizes in one page, in bytes.
const PAGE_SIZE: usize = 16 * 1024;
const CLOCK_SAVE_INTERVAL: u64 = 60_000;
/// How long an inception is kept without any delegation, in milliseconds.
const LONE_INCEPTION_LIFETIME: u64 = 3_600_000;

/// What happened to a valid record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Accepted,
    Duplicate,
    /// The key signed another record for the same moment. Every Hub keeps
    /// the one with the lower hash, and both as evidence.
    Equivocated,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Duplicate => "duplicate",
            Self::Equivocated => "equivocated",
        }
    }
}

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

pub struct Store {
    db: Connection,
    network: Network,
    t_max: u64,
    saved_t_max: u64,
}

impl Store {
    pub fn open(path: &Path, network: Network) -> Result<Self> {
        let db =
            Connection::open(path).with_context(|| format!("cannot open {}", path.display()))?;
        Self::prepare(db, network)
    }

    pub fn in_memory(network: Network) -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?, network)
    }

    fn prepare(mut db: Connection, network: Network) -> Result<Self> {
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "FULL")?;
        let tx = db.transaction()?;
        match tx.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))? {
            0 => {
                tx.execute_batch(SCHEMA)?;
                tx.execute(
                    "INSERT INTO meta (network, t_max) VALUES (?1, 0)",
                    [network.0],
                )?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            SCHEMA_VERSION => {}
            other => bail!("the database has unknown schema version {other}"),
        }
        let (stored, t_max): ([u8; 8], u64) =
            tx.query_row("SELECT network, t_max FROM meta", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?;
        ensure!(
            stored == network.0,
            "the database belongs to another network"
        );
        tx.commit()?;
        Ok(Self {
            db,
            network,
            t_max,
            saved_t_max: t_max,
        })
    }

    pub fn network(&self) -> Network {
        self.network
    }

    /// Returns the effective time for a reading of the system clock. It never
    /// goes back, not even after a restart.
    pub fn advance_clock(&mut self, system: u64) -> Result<u64> {
        self.t_max = self.t_max.max(system);
        if self.t_max - self.saved_t_max >= CLOCK_SAVE_INTERVAL {
            self.save_clock()?;
        }
        Ok(self.t_max)
    }

    pub fn save_clock(&mut self) -> Result<()> {
        self.db
            .execute("UPDATE meta SET t_max = ?1", [self.t_max])?;
        self.saved_t_max = self.t_max;
        Ok(())
    }

    /// Processes records in order. The results are on disk when this returns.
    pub fn publish(&mut self, wires: &[&[u8]], now: u64) -> Result<Vec<Result<Outcome, Code>>> {
        let tx = self.db.transaction()?;
        let results = wires
            .iter()
            .map(|wire| accept(&tx, self.network, wire, now))
            .collect::<Result<_>>()?;
        tx.commit()?;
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
        tx.execute(
            "DELETE FROM identities WHERE first_seen < ?1
             AND NOT EXISTS (SELECT 1 FROM delegations WHERE subject = identities.id)",
            [now.saturating_sub(LONE_INCEPTION_LIFETIME)],
        )?;
        tx.commit()?;
        Ok(())
    }
}

/// Applies the full acceptance rule to one record. The outer result carries
/// failures of the database, the inner one the verdict.
fn accept(
    tx: &Transaction,
    network: Network,
    wire: &[u8],
    now: u64,
) -> Result<Result<Outcome, Code>> {
    let record = match Record::parse(wire) {
        Ok(record) => record,
        Err(code) => return Ok(Err(code)),
    };
    if let Err(code) = record.check_network(network) {
        return Ok(Err(code));
    }
    if record.record_type() == RecordType::Inception {
        return accept_inception(tx, &record, now);
    }
    let subject = record.subject_id();
    let Some(inception) = load_inception(tx, subject)? else {
        return Ok(Err(Code::BadChain));
    };
    let identity = build_identity(&inception, &load_delegations(tx, subject)?)?;
    if record.record_type() == RecordType::Delegation {
        return accept_delegation(tx, identity, &record, now);
    }
    match identity.verify(&record, now) {
        Ok(valid_until) => Ok(Ok(accept_version(tx, &record, valid_until)?)
            .and_then(|outcome| outcome.ok_or(Code::Stale))),
        Err(code) => Ok(Err(code)),
    }
}

fn accept_inception(tx: &Transaction, record: &Record, now: u64) -> Result<Result<Outcome, Code>> {
    if let Err(code) = Identity::from_inception(record) {
        return Ok(Err(code));
    }
    let added = tx.execute(
        "INSERT INTO identities (id, inception, first_seen) VALUES (?1, ?2, ?3)
         ON CONFLICT DO NOTHING",
        params![record.subject_id().0, record.wire(), now],
    )?;
    Ok(Ok(if added == 1 {
        Outcome::Accepted
    } else {
        Outcome::Duplicate
    }))
}

fn accept_delegation(
    tx: &Transaction,
    mut identity: Identity,
    record: &Record,
    now: u64,
) -> Result<Result<Outcome, Code>> {
    let result = identity.apply(record, now);
    if !matches!(result, Ok(Applied::Current) | Err(Code::Disputed)) {
        return Ok(result.map(|_| Outcome::Duplicate));
    }
    let subject = record.subject_id().0;
    let slot = std::str::from_utf8(record.tag()).context("slot names are ASCII")?;
    let generation = identity.generation(slot).context("the slot was just set")?;
    let keep_until = (generation + D_MAX) * 1000 + DELTA_MS;
    tx.execute(
        "INSERT INTO delegations (subject, slot, hash, wire, keep_until)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![subject, slot, record.hash().0, record.wire(), keep_until],
    )?;
    // Keep exactly what the identity keeps: the current delegation, or the
    // evidence of a dispute.
    let kept: Vec<RecordHash> = identity.evidence(slot).collect();
    let [first, last] = [kept.first(), kept.last()].map(|hash| hash.map(|hash| hash.0));
    tx.execute(
        "DELETE FROM delegations
         WHERE subject = ?1 AND slot = ?2 AND hash NOT IN (?3, ?4)",
        params![subject, slot, first, last],
    )?;
    // Either way, no stored record of this slot is valid any more.
    tx.execute(
        "DELETE FROM records WHERE subject = ?1 AND slot = ?2",
        params![subject, slot],
    )?;
    Ok(result.map(|_| Outcome::Accepted))
}

/// Compares a valid record with the greatest version seen. Returns `None` if
/// the record is out of date.
fn accept_version(tx: &Transaction, record: &Record, valid_until: u64) -> Result<Option<Outcome>> {
    let Signer::Slot { generation, .. } = record.signer() else {
        bail!("a valid record of this type is signed by a slot");
    };
    let hash = record.hash().0;
    let known: Option<(u64, u64, [u8; 32])> = tx
        .prepare_cached(
            "SELECT generation, ts, hash FROM versions
             WHERE type = ?1 AND subject = ?2 AND tag = ?3",
        )?
        .query_row(
            params![record.kind(), record.subject_id().0, record.tag()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;

    if let Some((known_generation, known_ts, known_hash)) = known {
        let (new, old) = ((*generation, record.ts()), (known_generation, known_ts));
        if new < old {
            return Ok(None);
        }
        if new == old {
            if hash == known_hash {
                return Ok(Some(Outcome::Duplicate));
            }
            let evidence = add_evidence(tx, record, *generation)?;
            let replaces = hash < known_hash;
            if replaces {
                put_version(tx, record, *generation, valid_until)?;
            }
            return Ok(match evidence {
                Evidence::New => Some(Outcome::Equivocated),
                Evidence::Known => Some(Outcome::Duplicate),
                Evidence::Unavailable => replaces.then_some(Outcome::Accepted),
            });
        }
    }
    put_version(tx, record, *generation, valid_until)?;
    Ok(Some(Outcome::Accepted))
}

fn put_version(tx: &Transaction, record: &Record, generation: u64, valid_until: u64) -> Result<()> {
    let Signer::Slot { slot, .. } = record.signer() else {
        bail!("a valid record of this type is signed by a slot");
    };
    let subject = record.subject_id().0;
    tx.prepare_cached(
        "INSERT OR REPLACE INTO records (type, subject, tag, slot, valid_until, wire)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?
    .execute(params![
        record.kind(),
        subject,
        record.tag(),
        slot,
        valid_until,
        record.wire()
    ])?;
    tx.prepare_cached(
        "INSERT OR REPLACE INTO versions (type, subject, tag, generation, ts, hash, keep_until)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![
        record.kind(),
        subject,
        record.tag(),
        generation,
        record.ts(),
        record.hash().0,
        keep_version_until(record)
    ])?;
    Ok(())
}

/// By this time every earlier version has expired.
fn keep_version_until(record: &Record) -> u64 {
    record.ts() + max_lifetime(record.kind()) + DELTA_MS
}

enum Evidence {
    New,
    /// The record is already part of the stored pair.
    Known,
    /// The other record has expired and was deleted, so nothing can be shown.
    Unavailable,
}

/// Keeps the two lowest hashes among the records signed for this moment, so
/// that every Hub ends up with the same pair.
fn add_evidence(tx: &Transaction, record: &Record, generation: u64) -> Result<Evidence> {
    type Version = ([u8; 32], Vec<u8>);
    let key = params![record.kind(), record.subject_id().0, record.tag()];
    let pair: Option<(u64, u64, Version, Version)> = tx
        .query_row(
            "SELECT generation, ts, low_hash, low_wire, high_hash, high_wire
             FROM equivocations WHERE type = ?1 AND subject = ?2 AND tag = ?3",
            key,
            |row| {
                let low = (row.get(2)?, row.get(3)?);
                let high = (row.get(4)?, row.get(5)?);
                Ok((row.get(0)?, row.get(1)?, low, high))
            },
        )
        .optional()?;
    let mut versions: Vec<Version> = match pair {
        Some((known_generation, ts, low, high))
            if (known_generation, ts) == (generation, record.ts()) =>
        {
            vec![low, high]
        }
        _ => {
            let stored: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT wire FROM records WHERE type = ?1 AND subject = ?2 AND tag = ?3",
                    key,
                    |row| row.get(0),
                )
                .optional()?;
            match stored {
                Some(wire) => vec![(stored_record(&wire)?.hash().0, wire)],
                None => return Ok(Evidence::Unavailable),
            }
        }
    };
    let hash = record.hash().0;
    if versions.iter().any(|(known, _)| *known == hash) {
        return Ok(Evidence::Known);
    }
    versions.push((hash, record.wire().to_vec()));
    versions.sort();
    if versions.get(2).is_some_and(|(dropped, _)| *dropped == hash) {
        return Ok(Evidence::New);
    }
    tx.execute(
        "INSERT OR REPLACE INTO equivocations
         (type, subject, tag, generation, ts, low_hash, low_wire, high_hash, high_wire, keep_until)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            record.kind(),
            record.subject_id().0,
            record.tag(),
            generation,
            record.ts(),
            versions[0].0,
            versions[0].1,
            versions[1].0,
            versions[1].1,
            keep_version_until(record)
        ],
    )?;
    Ok(Evidence::New)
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
