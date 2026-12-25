CREATE TABLE meta (
    network    BLOB    NOT NULL,
    t_max      INTEGER NOT NULL,  -- latest time seen, Unix milliseconds
    run_id     BLOB    NOT NULL,  -- also kept outside the database
    is_clean   INTEGER NOT NULL,  -- whether the last run ended normally
    recovering INTEGER NOT NULL,
    log_id     BLOB    NOT NULL,
    horizon    INTEGER NOT NULL   -- log positions up to here may be incomplete
) STRICT;

-- The games whose records are stored. Empty if there is no restriction.
CREATE TABLE scope (
    game BLOB PRIMARY KEY
) STRICT, WITHOUT ROWID;

CREATE TABLE identities (
    id         BLOB    PRIMARY KEY,
    inception  BLOB    NOT NULL,
    first_seen INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

-- The current delegation of each slot, or two if the slot is disputed.
CREATE TABLE delegations (
    row        INTEGER PRIMARY KEY,
    subject    BLOB    NOT NULL,
    slot       TEXT    NOT NULL,
    generation INTEGER NOT NULL,
    ts         INTEGER NOT NULL,
    hash       BLOB    NOT NULL UNIQUE,
    wire       BLOB    NOT NULL,
    keep_until INTEGER NOT NULL
) STRICT;
CREATE INDEX delegations_by_slot ON delegations (subject, slot, hash);

CREATE TABLE records (
    row         INTEGER PRIMARY KEY,
    type        TEXT    NOT NULL,
    subject     BLOB    NOT NULL,
    tag         BLOB    NOT NULL,
    slot        TEXT    NOT NULL,
    generation  INTEGER NOT NULL,
    ts          INTEGER NOT NULL,
    hash        BLOB    NOT NULL,
    valid_until INTEGER NOT NULL,
    wire        BLOB    NOT NULL,
    game        TEXT,              -- only for servers in the catalog
    UNIQUE (type, subject, tag)
) STRICT;
CREATE INDEX records_in_catalog ON records (row) WHERE game IS NOT NULL;
CREATE INDEX records_by_game ON records (game, row) WHERE game IS NOT NULL;
CREATE INDEX records_by_hash ON records (hash);
CREATE INDEX records_by_slot ON records (subject, slot);
CREATE INDEX records_by_end ON records (valid_until);

-- The greatest version seen of each record. Outlives the record itself, so
-- that an older version cannot return.
CREATE TABLE versions (
    type       TEXT    NOT NULL,
    subject    BLOB    NOT NULL,
    tag        BLOB    NOT NULL,
    generation INTEGER NOT NULL,
    ts         INTEGER NOT NULL,
    hash       BLOB    NOT NULL,
    keep_until INTEGER NOT NULL,
    PRIMARY KEY (type, subject, tag)
) STRICT;
CREATE INDEX versions_by_end ON versions (keep_until);

-- Proof that a key signed two different records for the same moment. For each
-- record, the pair of the newest such moment with the two lowest hashes.
CREATE TABLE equivocations (
    row         INTEGER PRIMARY KEY,
    type        TEXT    NOT NULL,
    subject     BLOB    NOT NULL,
    tag         BLOB    NOT NULL,
    generation  INTEGER NOT NULL,
    ts          INTEGER NOT NULL,
    low_hash    BLOB    NOT NULL,
    low_slot    TEXT    NOT NULL,
    low_wire    BLOB    NOT NULL,
    high_hash   BLOB    NOT NULL,
    high_slot   TEXT    NOT NULL,
    high_wire   BLOB    NOT NULL,
    valid_until INTEGER NOT NULL,  -- while both records are valid
    keep_until  INTEGER NOT NULL,
    UNIQUE (type, subject, tag)
) STRICT;
CREATE INDEX equivocations_by_subject ON equivocations (subject);
CREATE INDEX equivocations_by_low_hash ON equivocations (low_hash);
CREATE INDEX equivocations_by_high_hash ON equivocations (high_hash);

-- Changes in the order in which they happened. Compacted: one entry for each
-- record, and one for each half of a pair kept as evidence.
CREATE TABLE changes (
    pos        INTEGER PRIMARY KEY AUTOINCREMENT,
    type       TEXT    NOT NULL,
    subject    BLOB    NOT NULL,
    tag        BLOB    NOT NULL,
    generation INTEGER NOT NULL,
    ts         INTEGER NOT NULL,
    hash       BLOB    NOT NULL,
    evidence   INTEGER NOT NULL,
    at         INTEGER NOT NULL
) STRICT;
CREATE INDEX changes_by_key ON changes (type, subject, tag);
CREATE INDEX changes_by_time ON changes (at);

-- How far the log of each neighbour has been read.
CREATE TABLE cursors (
    neighbour TEXT    PRIMARY KEY,
    log_id    BLOB    NOT NULL,
    pos       INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

-- Headers of records that were refused only for now.
CREATE TABLE deferred (
    neighbour  TEXT    NOT NULL,
    type       TEXT    NOT NULL,
    subject    BLOB    NOT NULL,
    tag        BLOB    NOT NULL,
    generation INTEGER NOT NULL,
    ts         INTEGER NOT NULL,
    hash       BLOB    NOT NULL,
    evidence   INTEGER NOT NULL,
    PRIMARY KEY (neighbour, hash)
) STRICT, WITHOUT ROWID;
