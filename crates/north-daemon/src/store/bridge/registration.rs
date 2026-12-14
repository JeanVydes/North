//! Host eligibility and original stream are registered before any lease.
use north_runtime::{Owner, SessionId, StoreError};
use raep_ports::DurableStorageError;
use raep_types::StreamId;
use rusqlite::{Connection, OptionalExtension, params};

use super::{ResultOf, coordinates, exists, integrity, sql, storage};

pub(in crate::store) fn register(
    db: &Connection,
    owner: &Owner,
    session: &SessionId,
) -> ResultOf<()> {
    let [p, s, id] = coordinates(owner, session);
    db.execute(
        "INSERT INTO bridge_sessions VALUES(?,?,?,?,0,0)",
        params![p, s, id, StreamId::generate().as_str()],
    )
    .map_err(sql)?;
    Ok(())
}

pub(in crate::store) fn check_created(
    db: &Connection,
    owner: &Owner,
    session: &SessionId,
) -> ResultOf<()> {
    registered(db, owner, session)
        .map(|_| ())
        .map_err(|_| StoreError::Corrupt)
}

pub(super) fn registered(
    db: &Connection,
    owner: &Owner,
    session: &SessionId,
) -> Result<(StreamId, i64), DurableStorageError> {
    let (stored, generation): (String, i64) = db.query_row(
        "SELECT stream,generation FROM bridge_sessions WHERE principal=? AND scope=? AND session=?",
        coordinates(owner, session),
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional().map_err(|_| storage())?.ok_or_else(integrity)?;
    Ok((StreamId::new(stored).map_err(|_| integrity())?, generation))
}

struct RegisteredStream {
    stream: StreamId,
    claimed: bool,
    existing: Option<String>,
}

fn checked_stream(
    db: &Connection,
    owner: &Owner,
    id: &SessionId,
) -> Result<RegisteredStream, DurableStorageError> {
    if !exists(db, owner, id).map_err(|_| storage())? {
        return Err(integrity());
    }
    let (stream, claimed, existing): (String, bool, Option<String>) = db
        .query_row(
            "SELECT b.stream,b.claimed,r.stream FROM bridge_sessions b
         LEFT JOIN resources r USING(principal,scope,session)
         WHERE b.principal=? AND b.scope=? AND b.session=?",
            coordinates(owner, id),
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|_| storage())?
        .ok_or_else(integrity)?;
    Ok(RegisteredStream {
        stream: StreamId::new(stream).map_err(|_| integrity())?,
        claimed,
        existing,
    })
}

pub(in crate::store) fn stream(
    db: &Connection,
    owner: &Owner,
    id: &raep_types::SessionId,
) -> Result<StreamId, DurableStorageError> {
    let id = SessionId::new(id.as_str()).map_err(|_| integrity())?;
    let stored = checked_stream(db, owner, &id)?;
    if !stored.claimed || stored.existing.as_deref() != Some(stored.stream.as_str()) {
        return Err(integrity());
    }
    Ok(stored.stream)
}

pub(in crate::store) fn claim(
    db: &Connection,
    owner: &Owner,
    id: &raep_types::SessionId,
) -> Result<StreamId, DurableStorageError> {
    let id = SessionId::new(id.as_str()).map_err(|_| integrity())?;
    let stored = checked_stream(db, owner, &id)?;
    if stored.claimed {
        if stored.existing.as_deref() != Some(stored.stream.as_str()) {
            return Err(integrity());
        }
        return Ok(stored.stream);
    }
    let coords = coordinates(owner, &id);
    let existing_row: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM resources WHERE principal=? AND scope=? AND session=?)",
            coords,
            |r| r.get(0),
        )
        .map_err(|_| storage())?;
    if existing_row {
        return Err(integrity());
    }
    let wrote = db.execute(
        "UPDATE bridge_sessions SET claimed=1 WHERE principal=? AND scope=? AND session=? AND claimed=0",
        coords,
    ).map_err(|_| storage())?;
    if wrote != 1 {
        return Err(integrity());
    }
    Ok(stored.stream)
}
