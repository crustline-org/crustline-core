//! Keeps the database within its size. Anybody can publish records, so
//! without a limit anybody could fill the disk.

use anyhow::Result;
use crustline_core::Code;
use crustline_core::record::SubjectId;
use rusqlite::{Connection, OptionalExtension, Transaction};

use super::Store;
use super::accept::Refusal;
use super::pictures::total_size;

/// Most records of one identity.
pub const MAX_RECORDS: usize = 1000;
/// Largest database without its pictures, in bytes. Room for hundreds of thousands of servers.
pub(super) const MAX_SIZE: u64 = 1 << 30;

/// For databases made before these limits.
pub(super) const INDEXES: &str = "
CREATE INDEX IF NOT EXISTS versions_by_subject ON versions (subject);
CREATE INDEX IF NOT EXISTS changes_by_subject ON changes (subject);
CREATE INDEX IF NOT EXISTS identities_by_age ON identities (first_seen);
";

/// Whether an identity may have one more record.
pub(super) fn check_count(tx: &Transaction, subject: SubjectId) -> Result<Result<(), Refusal>> {
    let count: usize = tx
        .prepare_cached("SELECT count(*) FROM versions WHERE subject = ?1")?
        .query_row([subject.0], |row| row.get(0))?;
    Ok(if count < MAX_RECORDS {
        Ok(())
    } else {
        Err(Code::Policy.into())
    })
}

/// The size of everything in the database except for pictures, which have a
/// limit of their own, and without space that is free again.
fn size(db: &Connection) -> Result<u64> {
    let read = |name| db.pragma_query_value(None, name, |row| row.get::<_, u64>(0));
    let pages = read("page_count")?.saturating_sub(read("freelist_count")?);
    let bytes = pages * read("page_size")?;
    Ok(bytes.saturating_sub(total_size(db)?))
}

/// Deletes an identity and everything that belongs to it.
fn forget(tx: &Transaction, subject: SubjectId) -> Result<()> {
    for sql in [
        "DELETE FROM records WHERE subject = ?1",
        "DELETE FROM versions WHERE subject = ?1",
        "DELETE FROM equivocations WHERE subject = ?1",
        "DELETE FROM delegations WHERE subject = ?1",
        "DELETE FROM changes WHERE subject = ?1",
        "DELETE FROM identities WHERE id = ?1",
    ] {
        tx.prepare_cached(sql)?.execute([subject.0])?;
    }
    Ok(())
}

impl Store {
    /// If the database is too large, forgets the identities that this Hub has
    /// known for the shortest time, with all their records. A flood consists
    /// of new ones, and servers that have been here before stay listed.
    pub(super) fn make_room(&mut self) -> Result<()> {
        let before = size(&self.db)?;
        // Identities that were forgotten are not worth waiting for.
        self.admission.is_full = before > self.max_size / 10 * 9;
        if before <= self.max_size {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        // A little more than needed, so that this does not happen every time.
        while size(&tx)? > self.max_size / 100 * 98 {
            let newest = tx
                .prepare_cached("SELECT id FROM identities ORDER BY first_seen DESC LIMIT 1")?
                .query_row([], |row| row.get(0))
                .optional()?;
            let Some(newest) = newest else {
                break;
            };
            forget(&tx, SubjectId(newest))?;
        }
        tx.commit()?;
        Ok(())
    }
}
