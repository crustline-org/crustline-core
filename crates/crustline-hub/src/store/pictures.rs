//! Pictures that stored records or the approved list name.
//!
//! Anybody can send a picture, but only one that a valid record or the list names is
//! kept, and only for as long as that is so. The operator can block a
//! picture, or all pictures of a server.

use std::path::Path;

use anyhow::{Context, Result, ensure};
use crustline_core::picture::{Picture, PictureHash, Size, named_by};
use crustline_core::profile;
use crustline_core::record::{Record, SubjectId};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::Store;

/// Most pictures of one server, which may name one for each of its games.
pub const MAX_PICTURES: usize = 8;
/// Largest sum of all pictures, in bytes. Room for thousands of servers.
pub(super) const MAX_SIZE: u64 = 1 << 30;

/// Created whenever a database is opened, like the table of Hubs. The size is
/// in an index, so the pictures are not read to add up their sizes.
const TABLES: &str = "
CREATE TABLE IF NOT EXISTS pictures (
    hash  BLOB    PRIMARY KEY,
    size  INTEGER NOT NULL,
    bytes BLOB    NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS pictures_by_size ON pictures (size);

-- Which stored record names which picture.
CREATE TABLE IF NOT EXISTS picture_uses (
    record  INTEGER PRIMARY KEY,  -- the row in `records`
    subject BLOB    NOT NULL,
    hash    BLOB    NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS picture_uses_by_hash ON picture_uses (hash);
CREATE INDEX IF NOT EXISTS picture_uses_by_subject ON picture_uses (subject);
CREATE TRIGGER IF NOT EXISTS end_picture_use AFTER DELETE ON records BEGIN
    DELETE FROM picture_uses WHERE record = old.row;
END;

-- Pictures and servers. Both are named by 32 bytes that nobody can choose.
CREATE TABLE IF NOT EXISTS blocked_pictures (
    id BLOB PRIMARY KEY
) STRICT, WITHOUT ROWID;

-- What may be stored and shown.
CREATE TEMP VIEW allowed_pictures AS
    SELECT picture_uses.hash, picture_uses.subject, first_seen, valid_until, type
    FROM picture_uses
    JOIN records ON records.row = picture_uses.record
    JOIN identities ON identities.id = picture_uses.subject
    WHERE NOT EXISTS (SELECT 1 FROM blocked_pictures
                      WHERE id IN (picture_uses.hash, picture_uses.subject))
    -- The owner of the launcher has seen these. They may be as large as those of a
    -- join screen, never end, and count as the oldest.
    UNION ALL
    SELECT hash, NULL, 0, 9223372036854775807, 'server.profile'
    FROM approved_pictures
    WHERE hash NOT IN (SELECT id FROM blocked_pictures);
";

/// What happened to a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reception {
    Accepted,
    Duplicate,
    /// No valid record names it for a use that permits its size, it is blocked,
    /// or there is no room.
    Unwanted,
}

impl Reception {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Duplicate => "duplicate",
            Self::Unwanted => "unwanted",
        }
    }
}

/// A stored picture, for the operator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredPicture {
    pub hash: PictureHash,
    pub size: u64,
    pub servers: Vec<SubjectId>,
}

pub(super) fn prepare(db: &Connection) -> Result<()> {
    db.execute_batch(TABLES)?;
    // An older program may have used this database in the meantime. It does not
    // end the use of a record that it replaces.
    db.execute(
        "DELETE FROM picture_uses WHERE NOT EXISTS
         (SELECT 1 FROM records WHERE row = record AND subject = picture_uses.subject)",
        [],
    )?;
    Ok(())
}

/// Notes which picture the record in this row names.
pub(super) fn note_use(tx: &Transaction, record: &Record, row: i64) -> Result<()> {
    let Some(hash) = named_by(record) else {
        return Ok(());
    };
    let subject = record.subject_id().0;
    let count: usize = tx
        .prepare_cached("SELECT count(*) FROM picture_uses WHERE subject = ?1")?
        .query_row([subject], |row| row.get(0))?;
    if count < MAX_PICTURES {
        tx.prepare_cached("INSERT INTO picture_uses (record, subject, hash) VALUES (?1, ?2, ?3)")?
            .execute(params![row, subject, hash.0])?;
    }
    Ok(())
}

/// The size of all pictures together.
pub(super) fn total_size(db: &Connection) -> Result<u64> {
    let mut query = db.prepare_cached("SELECT coalesce(sum(size), 0) FROM pictures")?;
    Ok(query.query_row([], |row| row.get(0))?)
}

/// Why a picture may be stored and shown.
struct Permission {
    /// When this Hub first saw a server that names it.
    since: u64,
    /// The largest use.
    size: Size,
}

fn permission(db: &Connection, hash: PictureHash, now: u64) -> Result<Option<Permission>> {
    let mut query = db.prepare_cached(
        "SELECT min(first_seen), max(type = ?3) FROM allowed_pictures
         WHERE hash = ?1 AND valid_until >= ?2",
    )?;
    let permission = query.query_row(params![hash.0, now, profile::KIND], |row| {
        let Some(since) = row.get(0)? else {
            return Ok(None);
        };
        let size = if row.get(1)? {
            Size::Screen
        } else {
            Size::List
        };
        Ok(Some(Permission { since, size }))
    });
    Ok(permission?)
}

fn is_stored(db: &Connection, hash: PictureHash) -> Result<bool> {
    let mut query = db.prepare_cached("SELECT 1 FROM pictures WHERE hash = ?1")?;
    Ok(query.exists([hash.0])?)
}

/// The stored picture whose server this Hub has known for the shortest time.
fn newest(db: &Connection) -> Result<Option<(PictureHash, u64)>> {
    let mut query = db.prepare_cached(
        "SELECT hash, min(first_seen) AS since
         FROM pictures JOIN allowed_pictures USING (hash)
         GROUP BY hash ORDER BY since DESC LIMIT 1",
    )?;
    let newest = query.query_row([], |row| Ok((PictureHash(row.get(0)?), row.get(1)?)));
    Ok(newest.optional()?)
}

impl Store {
    /// Whether a picture is missing here and would be kept.
    pub fn wants_picture(&self, hash: PictureHash, now: u64) -> Result<bool> {
        let Some(Permission { since, size }) = permission(&self.db, hash, now)? else {
            return Ok(false);
        };
        Ok(!is_stored(&self.db, hash)? && self.has_room_for(size.max_bytes(), since)?)
    }

    /// Whether there is room, or would be without the pictures of servers that
    /// this Hub has known for a shorter time. A flood consists of those.
    fn has_room_for(&self, size: usize, since: u64) -> Result<bool> {
        if total_size(&self.db)? + size as u64 <= self.max_pictures {
            return Ok(true);
        }
        Ok(newest(&self.db)?.is_some_and(|(_, newest)| newest > since))
    }

    /// Some of the pictures that are missing. Chosen at random, so that those
    /// that nobody has do not stand in the way of the others.
    pub fn missing_pictures(&self, limit: usize, now: u64) -> Result<Vec<PictureHash>> {
        let mut query = self.db.prepare_cached(
            "SELECT DISTINCT hash FROM allowed_pictures
             WHERE valid_until >= ?1 AND hash NOT IN (SELECT hash FROM pictures)
             ORDER BY random() LIMIT ?2",
        )?;
        let hashes = query.query_map(params![now, limit], |row| row.get(0).map(PictureHash))?;
        let hashes = hashes.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut wanted = Vec::new();
        for hash in hashes {
            if self.wants_picture(hash, now)? {
                wanted.push(hash);
            }
        }
        Ok(wanted)
    }

    /// Stores a picture if a valid record names it.
    pub fn take_picture(&mut self, picture: &Picture, now: u64) -> Result<Reception> {
        let (hash, bytes) = (picture.hash(), picture.bytes());
        let permission = permission(&self.db, hash, now)?;
        let permission = permission.filter(|permission| picture.fits(permission.size));
        let Some(Permission { since, .. }) = permission else {
            return Ok(Reception::Unwanted);
        };
        if is_stored(&self.db, hash)? {
            return Ok(Reception::Duplicate);
        }
        let tx = self.db.transaction()?;
        while total_size(&tx)? + bytes.len() as u64 > self.max_pictures {
            match newest(&tx)? {
                Some((newest, first_seen)) if first_seen > since => {
                    tx.execute("DELETE FROM pictures WHERE hash = ?1", [newest.0])?;
                }
                // What was deleted so far comes back, because nothing is saved.
                _ => return Ok(Reception::Unwanted),
            }
        }
        tx.execute(
            "INSERT INTO pictures (hash, size, bytes) VALUES (?1, ?2, ?3)",
            params![hash.0, bytes.len(), bytes],
        )?;
        tx.commit()?;
        Ok(Reception::Accepted)
    }

    /// `None` if it is not here, or may no longer be shown.
    pub fn picture(&self, hash: PictureHash, now: u64) -> Result<Option<Vec<u8>>> {
        if permission(&self.db, hash, now)?.is_none() {
            return Ok(None);
        }
        let mut query = self
            .db
            .prepare_cached("SELECT bytes FROM pictures WHERE hash = ?1")?;
        Ok(query.query_row([hash.0], |row| row.get(0)).optional()?)
    }
}

/// Deletes pictures that no record names any more, and those that are blocked.
pub(super) fn purge(tx: &Transaction) -> Result<()> {
    tx.execute(
        "DELETE FROM pictures WHERE hash NOT IN (SELECT hash FROM allowed_pictures)",
        [],
    )?;
    Ok(())
}

/// What the operator can do with the pictures of a Hub, also while it runs.
pub struct PictureDesk {
    db: Connection,
}

impl PictureDesk {
    /// Opens the database of a Hub, which has to exist.
    pub fn open(database: &Path) -> Result<Self> {
        ensure!(
            database.exists(),
            "there is no database {}",
            database.display()
        );
        let db = Connection::open(database)
            .with_context(|| format!("cannot open {}", database.display()))?;
        db.busy_timeout(super::BUSY_TIMEOUT)?;
        let has_pictures = db
            .prepare("SELECT 1 FROM sqlite_schema WHERE name = 'blocked_pictures'")?
            .exists([])?;
        ensure!(
            has_pictures,
            "{} was not used by a Hub that stores pictures",
            database.display()
        );
        Ok(Self { db })
    }

    /// The stored pictures, the largest first.
    pub fn list(&self) -> Result<Vec<StoredPicture>> {
        let mut pictures = self
            .db
            .prepare("SELECT hash, size FROM pictures ORDER BY size DESC, hash")?;
        let mut servers = self
            .db
            .prepare("SELECT DISTINCT subject FROM picture_uses WHERE hash = ?1")?;
        let mut rows = pictures.query([])?;
        let mut list = Vec::new();
        while let Some(row) = rows.next()? {
            let hash: [u8; 32] = row.get(0)?;
            let servers = servers.query_map([hash], |row| row.get(0).map(SubjectId))?;
            list.push(StoredPicture {
                hash: PictureHash(hash),
                size: row.get(1)?,
                servers: servers.collect::<rusqlite::Result<_>>()?,
            });
        }
        Ok(list)
    }

    pub fn blocked(&self) -> Result<Vec<[u8; 32]>> {
        let mut query = self
            .db
            .prepare("SELECT id FROM blocked_pictures ORDER BY id")?;
        let ids = query.query_map([], |row| row.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// Never shows this picture again, or any picture of this server. The Hub
    /// deletes the files within a minute.
    pub fn block(&self, id: [u8; 32]) -> Result<()> {
        let sql = "INSERT INTO blocked_pictures (id) VALUES (?1) ON CONFLICT DO NOTHING";
        self.db.execute(sql, [id])?;
        Ok(())
    }

    /// Returns whether it was blocked.
    pub fn allow(&self, id: [u8; 32]) -> Result<bool> {
        let sql = "DELETE FROM blocked_pictures WHERE id = ?1";
        Ok(self.db.execute(sql, [id])? == 1)
    }
}
