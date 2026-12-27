//! The rules that decide which records a Hub keeps.

use anyhow::{Context, Result, bail};
use crustline_core::announcement::Announcement;
use crustline_core::identity::{Applied, D_MAX, Identity};
use crustline_core::record::{Network, Record, RecordHash, RecordType, Signer, max_lifetime};
use crustline_core::{Code, DELTA_MS};
use rusqlite::{OptionalExtension, Transaction, params};

use super::pictures::note_use;
use super::replicate::{Header, append_change};
use super::room::check_count;
use super::scope::Scope;
use super::{Moment, build_identity, load_delegations, load_inception, stored_record};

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

pub(super) struct Refusal {
    pub code: Code,
    /// The same record may be accepted later: it is early, or signed under a
    /// delegation that this Hub does not know yet.
    pub may_change: bool,
}

impl From<Code> for Refusal {
    fn from(code: Code) -> Self {
        Self {
            code,
            may_change: code == Code::FutureTs,
        }
    }
}

/// What this Hub is willing to store.
pub(super) struct Admission {
    pub network: Network,
    pub scope: Scope,
    /// There is hardly room for more, so identities may have been forgotten.
    pub is_full: bool,
}

/// The outer result carries failures of the database, the inner one the
/// verdict.
pub(super) type Verdict<T> = Result<Result<T, Refusal>>;

/// A record that has passed every check except the comparison of versions.
struct Valid<'a> {
    record: &'a Record,
    slot: &'a str,
    generation: u64,
    valid_until: u64,
}

impl Valid<'_> {
    /// Orders versions of one record, except for the hash.
    fn moment(&self) -> Moment {
        (self.generation, self.record.ts())
    }

    /// By this time every earlier version has expired.
    fn keep_until(&self) -> u64 {
        self.record.ts() + max_lifetime(self.record.kind()) + DELTA_MS
    }

    fn header(&self) -> Header {
        Header {
            kind: self.record.kind().to_owned(),
            subject: self.record.subject_id(),
            tag: self.record.tag().to_vec(),
            generation: self.generation,
            ts: self.record.ts(),
            hash: self.record.hash(),
            evidence: false,
        }
    }

    fn half(&self) -> Half {
        Half {
            hash: self.record.hash().0,
            slot: self.slot.to_owned(),
            wire: self.record.wire().to_vec(),
            valid_until: self.valid_until,
        }
    }
}

/// Applies the full acceptance rule to one record.
pub(super) fn accept(
    tx: &Transaction,
    admission: &Admission,
    wire: &[u8],
    now: u64,
) -> Verdict<Outcome> {
    let record = match parse(admission.network, wire) {
        Ok(record) => record,
        Err(code) => return Ok(Err(code.into())),
    };
    match record.record_type() {
        RecordType::Inception => accept_inception(tx, &record, now),
        RecordType::Delegation => accept_delegation(tx, &record, now),
        RecordType::Other => match verify(tx, admission, &record, now)? {
            Ok(valid) => accept_version(tx, &valid, now),
            Err(refusal) => Ok(Err(refusal)),
        },
    }
}

/// Accepts two records that prove a contradiction. Unlike [`accept`], this
/// keeps the proof even if a newer version of the record is known.
pub(super) fn accept_pair(
    tx: &Transaction,
    admission: &Admission,
    wires: [&[u8]; 2],
    now: u64,
) -> Verdict<Outcome> {
    if let [Ok(a), Ok(b)] = wires.map(|wire| parse(admission.network, wire))
        && [&a, &b].map(Record::record_type) == [RecordType::Other; 2]
        && let [Ok(a), Ok(b)] = [
            verify(tx, admission, &a, now)?,
            verify(tx, admission, &b, now)?,
        ]
        && is_contradiction(&a, &b)
        && greatest_version(tx, a.record)?.is_some_and(|(moment, _)| moment > a.moment())
    {
        let is_news = keep_evidence(tx, &a, [a.half(), b.half()], now)?;
        return Ok(Ok(if is_news {
            Outcome::Equivocated
        } else {
            Outcome::Duplicate
        }));
    }
    // Not older than what is known, so the ordinary rule finds the
    // contradiction by itself.
    let first = accept(tx, admission, wires[0], now)?;
    let second = accept(tx, admission, wires[1], now)?;
    Ok(match (first, second) {
        (Err(refusal), _) | (_, Err(refusal)) if refusal.may_change => Err(refusal),
        (_, second) => second,
    })
}

fn is_contradiction(a: &Valid, b: &Valid) -> bool {
    let key = |valid: &Valid| {
        let record = valid.record;
        (
            record.kind().to_owned(),
            record.subject_id(),
            record.tag().to_vec(),
        )
    };
    key(a) == key(b) && a.moment() == b.moment() && a.record.hash() != b.record.hash()
}

pub(super) fn parse(network: Network, wire: &[u8]) -> Result<Record, Code> {
    let record = Record::parse(wire)?;
    record.check_network(network)?;
    Ok(record)
}

fn load_identity(tx: &Transaction, record: &Record) -> Result<Option<Identity>> {
    let subject = record.subject_id();
    load_inception(tx, subject)?
        .map(|inception| build_identity(&inception, &load_delegations(tx, subject)?))
        .transpose()
}

fn verify<'a>(
    tx: &Transaction,
    admission: &Admission,
    record: &'a Record,
    now: u64,
) -> Verdict<Valid<'a>> {
    if !admission.scope.contains(record.kind(), record.tag()) {
        return Ok(Err(Code::Policy.into()));
    }
    let Signer::Slot { slot, generation } = record.signer() else {
        bail!("only identity records are signed by the root key");
    };
    let identity = load_identity(tx, record)?;
    let result = match &identity {
        Some(identity) => identity.verify(record, now),
        None => Err(Code::BadChain),
    };
    Ok(match result {
        Ok(valid_until) => Ok(Valid {
            record,
            slot,
            generation: *generation,
            valid_until,
        }),
        Err(code @ (Code::BadChain | Code::Disputed)) => {
            // Whether the delegation may still arrive.
            let is_early = match identity {
                None => !admission.is_full,
                Some(identity) => match identity.generation(slot) {
                    None => identity.has_room_for(slot),
                    Some(known) => known < *generation,
                },
            };
            Err(Refusal {
                code,
                may_change: is_early && record.expires() > now,
            })
        }
        Err(code) => Err(code.into()),
    })
}

fn accept_inception(tx: &Transaction, record: &Record, now: u64) -> Verdict<Outcome> {
    if let Err(code) = Identity::from_inception(record) {
        return Ok(Err(code.into()));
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

fn accept_delegation(tx: &Transaction, record: &Record, now: u64) -> Verdict<Outcome> {
    let Some(mut identity) = load_identity(tx, record)? else {
        return Ok(Err(Code::BadChain.into()));
    };
    let result = identity.apply(record, now);
    let verdict = match result {
        Ok(Applied::Current) => Ok(Outcome::Accepted),
        Ok(Applied::Duplicate) => return Ok(Ok(Outcome::Duplicate)),
        Err(Code::Disputed) => Err(Code::Disputed.into()),
        Err(code) => return Ok(Err(code.into())),
    };
    let subject = record.subject_id();
    let slot = std::str::from_utf8(record.tag()).context("slot names are ASCII")?;
    // The current delegation, or the evidence of a dispute.
    let kept: Vec<RecordHash> = identity.evidence(slot).collect();
    if !kept.contains(&record.hash()) {
        return Ok(verdict);
    }
    let generation = identity.generation(slot).context("the slot was just set")?;
    tx.execute(
        "INSERT INTO delegations (subject, slot, generation, ts, hash, wire, keep_until)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            subject.0,
            slot,
            generation,
            record.ts(),
            record.hash().0,
            record.wire(),
            (generation + D_MAX) * 1000 + DELTA_MS
        ],
    )?;
    let [first, last] = [kept.first(), kept.last()].map(|hash| hash.map(|hash| hash.0));
    tx.execute(
        "DELETE FROM delegations WHERE subject = ?1 AND slot = ?2 AND hash NOT IN (?3, ?4)",
        params![subject.0, slot, first, last],
    )?;
    // Either way, no stored record of this slot is valid any more.
    tx.execute(
        "DELETE FROM records WHERE subject = ?1 AND slot = ?2",
        params![subject.0, slot],
    )?;
    tx.execute(
        "UPDATE equivocations SET valid_until = 0
         WHERE subject = ?1 AND (low_slot = ?2 OR high_slot = ?2)",
        params![subject.0, slot],
    )?;
    for hash in &kept {
        let ts = tx.query_row(
            "SELECT ts FROM delegations WHERE hash = ?1",
            [hash.0],
            |row| row.get(0),
        )?;
        let header = Header {
            kind: record.kind().to_owned(),
            subject,
            tag: record.tag().to_vec(),
            generation,
            ts,
            hash: *hash,
            evidence: kept.len() > 1,
        };
        append_change(tx, &header, &kept, now)?;
    }
    Ok(verdict)
}

/// The moment and the hash of the greatest version seen.
fn greatest_version(tx: &Transaction, record: &Record) -> Result<Option<(Moment, [u8; 32])>> {
    let mut query = tx.prepare_cached(
        "SELECT generation, ts, hash FROM versions
         WHERE type = ?1 AND subject = ?2 AND tag = ?3",
    )?;
    let version = query.query_row(
        params![record.kind(), record.subject_id().0, record.tag()],
        |row| Ok(((row.get(0)?, row.get(1)?), row.get(2)?)),
    );
    Ok(version.optional()?)
}

fn accept_version(tx: &Transaction, new: &Valid, now: u64) -> Verdict<Outcome> {
    let hash = new.record.hash().0;
    match greatest_version(tx, new.record)? {
        None => {
            if let Err(refusal) = check_count(tx, new.record.subject_id())? {
                return Ok(Err(refusal));
            }
        }
        Some((moment, _)) if new.moment() < moment => return Ok(Err(Code::Stale.into())),
        Some((moment, known)) if new.moment() == moment => {
            let stored = stored_half(tx, new.record)?;
            if hash == known && stored.is_some() {
                return Ok(Ok(Outcome::Duplicate));
            }
            // Without a stored record, the known one was dropped when the
            // scope changed, and is stored again.
            if let Some(stored) = stored {
                if hash < known {
                    put_version(tx, new)?;
                }
                return Ok(Ok(if keep_evidence(tx, new, [new.half(), stored], now)? {
                    Outcome::Equivocated
                } else {
                    Outcome::Duplicate
                }));
            }
            // The other record has expired and was deleted, so the
            // contradiction cannot be proven. The order still applies.
            if hash > known {
                return Ok(Err(Code::Stale.into()));
            }
        }
        _ => {}
    }
    put_version(tx, new)?;
    append_change(tx, &new.header(), &evidence_hashes(tx, new.record)?, now)?;
    Ok(Ok(Outcome::Accepted))
}

fn put_version(tx: &Transaction, new: &Valid) -> Result<()> {
    let record = new.record;
    let subject = record.subject_id().0;
    tx.prepare_cached(
        "INSERT OR REPLACE INTO records
         (type, subject, tag, slot, generation, ts, hash, valid_until, wire, game)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )?
    .execute(params![
        record.kind(),
        subject,
        record.tag(),
        new.slot,
        new.generation,
        record.ts(),
        record.hash().0,
        new.valid_until,
        record.wire(),
        Announcement::from_record(record).map(|announcement| announcement.game)
    ])?;
    note_use(tx, record, tx.last_insert_rowid())?;
    tx.prepare_cached(
        "INSERT OR REPLACE INTO versions (type, subject, tag, generation, ts, hash, keep_until)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![
        record.kind(),
        subject,
        record.tag(),
        new.generation,
        record.ts(),
        record.hash().0,
        new.keep_until()
    ])?;
    Ok(())
}

/// One of the two records that prove a contradiction.
#[derive(PartialEq, Eq)]
struct Half {
    hash: [u8; 32],
    slot: String,
    wire: Vec<u8>,
    valid_until: u64,
}

/// The stored version of a record, as one half of a proof.
fn stored_half(tx: &Transaction, record: &Record) -> Result<Option<Half>> {
    let half = tx.query_row(
        "SELECT hash, slot, wire, valid_until FROM records
         WHERE type = ?1 AND subject = ?2 AND tag = ?3",
        params![record.kind(), record.subject_id().0, record.tag()],
        |row| {
            Ok(Half {
                hash: row.get(0)?,
                slot: row.get(1)?,
                wire: row.get(2)?,
                valid_until: row.get(3)?,
            })
        },
    );
    Ok(half.optional()?)
}

fn evidence_hashes(tx: &Transaction, record: &Record) -> Result<Vec<RecordHash>> {
    let pair = tx.query_row(
        "SELECT low_hash, high_hash FROM equivocations
         WHERE type = ?1 AND subject = ?2 AND tag = ?3",
        params![record.kind(), record.subject_id().0, record.tag()],
        |row| Ok(vec![RecordHash(row.get(0)?), RecordHash(row.get(1)?)]),
    );
    Ok(pair.optional()?.unwrap_or_default())
}

/// Keeps proof of a contradiction. For each record, every Hub keeps the
/// newest moment that was signed twice, and of the records signed for that
/// moment the two with the lowest hashes. Returns whether `new` was unknown.
fn keep_evidence(tx: &Transaction, new: &Valid, halves: [Half; 2], now: u64) -> Result<bool> {
    let record = new.record;
    let known = tx
        .query_row(
            "SELECT generation, ts, low_wire, high_wire, low_slot, high_slot, valid_until
             FROM equivocations WHERE type = ?1 AND subject = ?2 AND tag = ?3",
            params![record.kind(), record.subject_id().0, record.tag()],
            |row| {
                let moment: Moment = (row.get(0)?, row.get(1)?);
                let wires: [Vec<u8>; 2] = [row.get(2)?, row.get(3)?];
                let slots: [String; 2] = [row.get(4)?, row.get(5)?];
                Ok((moment, wires, slots, row.get::<_, u64>(6)?))
            },
        )
        .optional()?;
    let mut pool = Vec::from(halves);
    let mut known_hashes = Vec::new();
    if let Some((moment, wires, slots, valid_until)) = known {
        if moment > new.moment() {
            return Ok(false);
        }
        if moment == new.moment() {
            for (wire, slot) in wires.into_iter().zip(slots) {
                let hash = stored_record(&wire)?.hash().0;
                known_hashes.push(hash);
                if pool.iter().all(|half| half.hash != hash) {
                    pool.push(Half {
                        hash,
                        slot,
                        wire,
                        valid_until,
                    });
                }
            }
        }
    }
    pool.sort_by_key(|half| half.hash);
    pool.truncate(2);
    let [low, high] = &pool[..] else {
        bail!("a contradiction needs two records");
    };
    if known_hashes == [low.hash, high.hash] {
        return Ok(!known_hashes.contains(&record.hash().0));
    }
    tx.execute(
        "INSERT OR REPLACE INTO equivocations
         (type, subject, tag, generation, ts, low_hash, low_slot, low_wire,
          high_hash, high_slot, high_wire, valid_until, keep_until)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            record.kind(),
            record.subject_id().0,
            record.tag(),
            new.generation,
            record.ts(),
            low.hash,
            low.slot,
            low.wire,
            high.hash,
            high.slot,
            high.wire,
            low.valid_until.min(high.valid_until),
            new.keep_until()
        ],
    )?;
    let pair = [RecordHash(high.hash), RecordHash(low.hash)];
    for hash in pair {
        let header = Header {
            hash,
            evidence: true,
            ..new.header()
        };
        append_change(tx, &header, &pair, now)?;
    }
    Ok(true)
}
