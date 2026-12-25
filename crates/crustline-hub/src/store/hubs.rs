//! The address book: Hubs that have proven their identity to this Hub.

use anyhow::Result;
use crustline_core::hub_announcement::{HubAnnouncement, KIND};
use crustline_core::record::SubjectId;
use rusqlite::{Connection, OptionalExtension, params};

use super::{ListedServer, Store, stored_record};

/// Created whenever a database is opened. Programs that do not know this table
/// ignore it, so the version of the schema stays the same.
const TABLE: &str = "
CREATE TABLE IF NOT EXISTS hubs (
    id        BLOB    PRIMARY KEY,
    address   TEXT    NOT NULL,
    last_seen INTEGER NOT NULL,  -- when it last proved its identity
    last_read INTEGER NOT NULL   -- when it was last synchronized with, or 0
) STRICT, WITHOUT ROWID;";

/// Most Hubs in the address book.
const MAX_HUBS: usize = 1000;
/// Most Hubs in one answer to `GET /crustline/v1/hubs`.
pub const MAX_SAMPLE: usize = 16;
/// Only Hubs seen within this time are told to others, in milliseconds.
const FRESH: u64 = 24 * 3_600_000;

/// An entry of the address book.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownHub {
    pub id: SubjectId,
    /// As in [`crustline_net::hub::HubAddress`], without the HubID.
    pub address: String,
    pub last_seen: u64,
    pub last_read: u64,
}

pub(super) fn prepare(db: &Connection) -> Result<()> {
    Ok(db.execute_batch(TABLE)?)
}

impl Store {
    /// Notes that a Hub has proven its identity at this address, and whether
    /// this Hub has synchronized with it.
    pub fn remember_hub(
        &mut self,
        id: SubjectId,
        address: &str,
        was_read: bool,
        now: u64,
    ) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO hubs (id, address, last_seen, last_read) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT DO UPDATE SET address = excluded.address,
                 last_seen = excluded.last_seen,
                 last_read = max(last_read, excluded.last_read)",
            params![id.0, address, now, if was_read { now } else { 0 }],
        )?;
        tx.execute(
            "DELETE FROM hubs WHERE id IN
             (SELECT id FROM hubs ORDER BY last_seen DESC LIMIT -1 OFFSET ?1)",
            [MAX_HUBS],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Everything in the address book, in random order.
    pub fn known_hubs(&self) -> Result<Vec<KnownHub>> {
        let mut query = self.db.prepare_cached(
            "SELECT id, address, last_seen, last_read FROM hubs ORDER BY random()",
        )?;
        let hubs = query.query_map([], |row| {
            Ok(KnownHub {
                id: SubjectId(row.get(0)?),
                address: row.get(1)?,
                last_seen: row.get(2)?,
                last_read: row.get(3)?,
            })
        })?;
        Ok(hubs.collect::<rusqlite::Result<_>>()?)
    }

    /// The valid announcement of a Hub. Its address is only a claim.
    pub fn hub_announcement(&self, id: SubjectId, now: u64) -> Result<Option<HubAnnouncement>> {
        let mut query = self.db.prepare_cached(
            "SELECT wire FROM records
             WHERE type = ?1 AND subject = ?2 AND tag = x'' AND valid_until >= ?3",
        )?;
        let wire: Option<Vec<u8>> = query
            .query_row(params![KIND, id.0, now], |row| row.get(0))
            .optional()?;
        let Some(wire) = wire else {
            return Ok(None);
        };
        Ok(HubAnnouncement::from_record(&stored_record(&wire)?))
    }

    /// Some Hubs with a valid announcement, whether or not anybody has checked
    /// their addresses.
    pub fn announced_hubs(&self, limit: usize, now: u64) -> Result<Vec<SubjectId>> {
        let mut query = self.db.prepare_cached(
            "SELECT subject FROM records WHERE type = ?1 AND valid_until >= ?2
             ORDER BY random() LIMIT ?3",
        )?;
        let ids = query.query_map(params![KIND, now, limit], |row| row.get(0).map(SubjectId))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// A random sample of the Hubs that this Hub has seen lately, with what is
    /// needed to verify their announcements.
    pub fn hub_sample(&self, now: u64) -> Result<Vec<ListedServer>> {
        let mut query = self.db.prepare_cached(
            "SELECT inception, delegations.wire, own.wire
             FROM hubs
             JOIN records AS own ON own.type = ?1 AND own.subject = hubs.id AND own.tag = x''
             JOIN identities ON identities.id = own.subject
             JOIN delegations USING (subject, slot, generation)
             WHERE last_seen >= ?2 AND valid_until >= ?3
             ORDER BY random() LIMIT ?4",
        )?;
        let oldest = now.saturating_sub(FRESH);
        let hubs = query.query_map(params![KIND, oldest, now, MAX_SAMPLE], |row| {
            Ok(ListedServer {
                inception: row.get(0)?,
                delegation: row.get(1)?,
                announcement: row.get(2)?,
            })
        })?;
        Ok(hubs.collect::<rusqlite::Result<_>>()?)
    }

    /// Forgets how far a neighbour was read that is one no longer.
    pub fn forget_neighbour(&mut self, neighbour: &str) -> Result<()> {
        let tx = self.db.transaction()?;
        for table in ["cursors", "deferred"] {
            let sql = format!("DELETE FROM {table} WHERE neighbour = ?1");
            tx.execute(&sql, [neighbour])?;
        }
        tx.commit()?;
        Ok(())
    }
}
