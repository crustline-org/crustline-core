CREATE TABLE meta (
    network BLOB    NOT NULL,
    t_max   INTEGER NOT NULL  -- latest time seen, Unix milliseconds
) STRICT;

CREATE TABLE identities (
    id         BLOB    PRIMARY KEY,
    inception  BLOB    NOT NULL,
    first_seen INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

-- The current delegation of each slot, or two if the slot is disputed.
CREATE TABLE delegations (
    subject    BLOB    NOT NULL,
    slot       TEXT    NOT NULL,
    hash       BLOB    NOT NULL,
    wire       BLOB    NOT NULL,
    keep_until INTEGER NOT NULL,
    PRIMARY KEY (subject, slot, hash)
) STRICT, WITHOUT ROWID;

CREATE TABLE records (
    type        TEXT    NOT NULL,
    subject     BLOB    NOT NULL,
    tag         BLOB    NOT NULL,
    slot        TEXT    NOT NULL,
    valid_until INTEGER NOT NULL,
    wire        BLOB    NOT NULL,
    PRIMARY KEY (type, subject, tag)
) STRICT;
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

-- Proof that a key signed two different records for the same moment.
CREATE TABLE equivocations (
    type       TEXT    NOT NULL,
    subject    BLOB    NOT NULL,
    tag        BLOB    NOT NULL,
    generation INTEGER NOT NULL,
    ts         INTEGER NOT NULL,
    low_hash   BLOB    NOT NULL,
    low_wire   BLOB    NOT NULL,
    high_hash  BLOB    NOT NULL,
    high_wire  BLOB    NOT NULL,
    keep_until INTEGER NOT NULL,
    PRIMARY KEY (type, subject, tag)
) STRICT;
CREATE INDEX equivocations_by_subject ON equivocations (subject);
