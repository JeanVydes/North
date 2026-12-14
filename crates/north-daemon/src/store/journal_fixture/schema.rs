//! Fixture schema has its own application ID. Never adopt a North host DB.

use super::{ResultOf, WallMillis, invalid, sql};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, limits::Limit};
use std::path::Path;

const APPLICATION: i64 = 0x4e52_4a46; // NRJF
const VERSION: i64 = 3;
pub(in super::super) const DDL: &str = "
CREATE TABLE clock (
    slot INTEGER PRIMARY KEY CHECK(slot=1),
    millis INTEGER NOT NULL CHECK(millis>=0),
    last_token INTEGER NOT NULL CHECK(last_token>=0)
) STRICT;
CREATE TABLE resources (
    principal TEXT NOT NULL, scope TEXT NOT NULL, session TEXT NOT NULL,
    holder TEXT, token INTEGER NOT NULL UNIQUE CHECK(token>0),
    deadline INTEGER, stream TEXT UNIQUE,
    high_water BLOB NOT NULL DEFAULT X'0000000000000000' CHECK(length(high_water)=8),
    CHECK((holder IS NULL)=(deadline IS NULL)),
    CHECK(stream IS NOT NULL OR high_water=X'0000000000000000'),
    PRIMARY KEY(principal,scope,session)
) STRICT, WITHOUT ROWID;
CREATE TABLE journal_events (
    principal TEXT NOT NULL, scope TEXT NOT NULL, session TEXT NOT NULL,
    sequence BLOB NOT NULL CHECK(length(sequence)=8 AND sequence<>X'0000000000000000'),
    entry BLOB NOT NULL CHECK(length(entry) BETWEEN 1 AND 98304),
    PRIMARY KEY(principal,scope,session,sequence),
    FOREIGN KEY(principal,scope,session) REFERENCES resources
) STRICT, WITHOUT ROWID;
CREATE TABLE pending_executions (
    principal TEXT NOT NULL, scope TEXT NOT NULL, session TEXT NOT NULL,
    execution TEXT NOT NULL,
    op_key BLOB NOT NULL CHECK(length(op_key) BETWEEN 1 AND 16384),
    pending BLOB NOT NULL CHECK(length(pending) BETWEEN 1 AND 98304),
    PRIMARY KEY(principal,scope,session,execution),
    FOREIGN KEY(principal,scope,session) REFERENCES resources
) STRICT, WITHOUT ROWID;
CREATE INDEX pending_operation ON pending_executions(principal,scope,session,op_key);
CREATE TABLE interaction_ledgers (
    principal TEXT NOT NULL, scope TEXT NOT NULL, session TEXT NOT NULL,
    body BLOB NOT NULL CHECK(length(body) BETWEEN 2 AND 98304),
    PRIMARY KEY(principal,scope,session),
    FOREIGN KEY(principal,scope,session) REFERENCES resources
) STRICT, WITHOUT ROWID;
CREATE TABLE operations (
    principal TEXT NOT NULL, scope TEXT NOT NULL, session TEXT NOT NULL,
    op_key BLOB NOT NULL CHECK(length(op_key) BETWEEN 1 AND 16384),
    fingerprint BLOB NOT NULL CHECK(length(fingerprint)=32),
    state TEXT NOT NULL CHECK(state IN ('in_flight','indeterminate','terminal')),
    kind TEXT NOT NULL CHECK(kind IN ('command','submission','invocation','interaction')),
    intent_ref BLOB CHECK(length(intent_ref) BETWEEN 1 AND 16384),
    outcome BLOB CHECK(length(outcome) BETWEEN 1 AND 98304),
    recorded_at INTEGER CHECK(recorded_at>=0),
    CHECK((kind IN ('invocation','interaction'))=(intent_ref IS NOT NULL)),
    CHECK((state='terminal')=(recorded_at IS NOT NULL)),
    CHECK((state='terminal')=(outcome IS NOT NULL)),
    CHECK(length(op_key)+coalesce(length(intent_ref),0)+coalesce(length(outcome),0)<=126976),
    PRIMARY KEY(principal,scope,op_key),
    FOREIGN KEY(principal,scope,session) REFERENCES resources
) STRICT, WITHOUT ROWID;
CREATE INDEX operation_session ON operations(principal,scope,session);
CREATE TABLE prepared_submissions (
    principal TEXT NOT NULL, scope TEXT NOT NULL, op_key BLOB NOT NULL,
    input BLOB NOT NULL CHECK(length(input) BETWEEN 1 AND 98304),
    PRIMARY KEY(principal,scope,op_key),
    FOREIGN KEY(principal,scope,op_key) REFERENCES operations ON DELETE CASCADE
) STRICT, WITHOUT ROWID;";

pub(in super::super) fn open(path: &Path) -> ResultOf<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let mut db = Connection::open_with_flags(path, flags).map_err(|error| sql(&error))?;
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 131_072)
        .map_err(|error| sql(&error))?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=EXTRA;",
    )
    .map_err(|error| sql(&error))?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|error| sql(&error))?;
    let app: i64 = tx
        .query_row("PRAGMA application_id", [], |r| r.get(0))
        .map_err(|error| sql(&error))?;
    let revision: i64 = tx
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|error| sql(&error))?;
    let objects: i64 = tx
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE sql IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .map_err(|error| sql(&error))?;
    match (app, revision, objects) {
        (0, 0, 0) => {
            tx.execute_batch(DDL).map_err(|error| sql(&error))?;
            tx.execute("INSERT INTO clock VALUES(1,0,0)", [])
                .map_err(|error| sql(&error))?;
            tx.pragma_update(None, "application_id", APPLICATION)
                .map_err(|error| sql(&error))?;
            tx.pragma_update(None, "user_version", VERSION)
                .map_err(|error| sql(&error))?;
        }
        (APPLICATION, VERSION, n) if usize::try_from(n).ok() == Some(DDL.matches(';').count()) => {
            validate(&tx)?;
        }
        _ => return Err(invalid("not a disposable journal database")),
    }
    tx.commit().map_err(|error| sql(&error))?;
    Ok(db)
}

fn validate(db: &Connection) -> ResultOf<()> {
    for statement in DDL.split_terminator(';') {
        let found: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE sql=?)",
                [statement.trim()],
                |row| row.get(0),
            )
            .map_err(|error| sql(&error))?;
        if !found {
            return Err(invalid("incompatible journal schema"));
        }
    }
    checked_clock(db)?;
    Ok(())
}

/// Called inside the same IMMEDIATE transaction as each mutation, before
/// pruning any rows. Detects a counter below surviving tokens, not rollback
/// of the entire database or deletion of all evidence for an old generation.
pub(in super::super) fn checked_clock(db: &Connection) -> ResultOf<WallMillis> {
    db.query_row(
        "SELECT millis FROM clock WHERE slot=1
         AND last_token>=coalesce((SELECT max(token) FROM resources),0)",
        [],
        |row| row.get(0).map(WallMillis),
    )
    .optional()
    .map_err(|error| sql(&error))?
    .ok_or_else(|| invalid("missing or inconsistent journal clock"))
}
