//! Typed conversion and transactional execution/observation updates.
use std::num::NonZeroUsize;

use north_runtime::{
    Cursor, Delta, ExecutionId, Observation, Outcome, Owner, Revision, Snapshot, State, StoreError,
    Usage,
};
use rusqlite::{Connection, OptionalExtension, params};

use super::{ResultOf, sql};

fn label(state: State) -> &'static str {
    match state {
        State::Admitted => "admitted",
        State::Active => "active",
        State::Cancelling => "cancelling",
        State::Terminal(Outcome::Completed) => "completed",
        State::Terminal(Outcome::Cancelled) => "cancelled",
        State::Terminal(Outcome::Failed) => "failed",
        State::Terminal(Outcome::Indeterminate) => "indeterminate",
    }
}

fn outcome(kind: &str) -> ResultOf<Outcome> {
    match kind {
        "completed" => Ok(Outcome::Completed),
        "cancelled" => Ok(Outcome::Cancelled),
        "failed" => Ok(Outcome::Failed),
        "indeterminate" => Ok(Outcome::Indeterminate),
        _ => Err(StoreError::Corrupt),
    }
}

pub(super) fn load(db: &Connection, owner: &Owner, id: &ExecutionId) -> ResultOf<Snapshot> {
    let (revision, cursor, tag, input, output, tail) = db
        .query_row(
            "SELECT revision,cursor,state,input_tokens,output_tokens,
                     (SELECT o.kind FROM observations o
                      WHERE o.principal=e.principal AND o.scope=e.scope
                        AND o.execution=e.execution AND o.position=e.cursor)
             FROM executions e
         WHERE principal=? AND scope=? AND execution=?",
            params![
                owner.principal().as_str(),
                owner.scope().as_str(),
                id.as_str()
            ],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<[u8; 8]>>(3)?,
                    r.get::<_, Option<[u8; 8]>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            },
        )
        .optional()
        .map_err(sql)?
        .ok_or(StoreError::Missing)?;
    let state = match tag.as_str() {
        "admitted" => State::Admitted,
        "active" => State::Active,
        "cancelling" => State::Cancelling,
        other => State::Terminal(outcome(other)?),
    };
    let expected_tail = match state {
        State::Admitted => None,
        State::Active | State::Cancelling if cursor == 1 => Some("started"),
        State::Active | State::Cancelling => Some("text"),
        State::Terminal(_) => Some(label(state)),
    };
    if tail.as_deref() != expected_tail {
        return Err(StoreError::Corrupt);
    }
    let usage = Usage::new(
        input.map(u64::from_be_bytes),
        output.map(u64::from_be_bytes),
    );
    Snapshot::restore(
        Revision::new(u64::try_from(revision).map_err(|_| StoreError::Corrupt)?),
        Cursor::new(u64::try_from(cursor).map_err(|_| StoreError::Corrupt)?),
        state,
        usage,
    )
    .map_err(|_| StoreError::Corrupt)
}

/// Called only inside the immediate transaction that verified the revision.
pub(super) fn commit(
    db: &Connection,
    owner: &Owner,
    id: &ExecutionId,
    updated: &Snapshot,
    event: Option<Observation>,
) -> ResultOf<()> {
    let p = owner.principal().as_str();
    let s = owner.scope().as_str();
    let usage = updated.usage();
    let changed = db
        .execute(
            "UPDATE executions SET revision=?,cursor=?,state=?,input_tokens=?,output_tokens=?
         WHERE principal=? AND scope=? AND execution=?",
            params![
                counter(updated.revision().get())?,
                counter(updated.cursor().get())?,
                label(updated.state()),
                usage.input().map(u64::to_be_bytes),
                usage.output().map(u64::to_be_bytes),
                p,
                s,
                id.as_str()
            ],
        )
        .map_err(sql)?;
    if changed != 1 {
        return Err(StoreError::Corrupt);
    }
    if let Some(observation) = event {
        let (kind, body) = match &observation {
            Observation::Started => ("started", None),
            Observation::Text(delta) => ("text", Some(delta.as_str())),
            Observation::Terminal(result) => (label(State::Terminal(*result)), None),
        };
        db.execute(
            "INSERT INTO observations VALUES (?,?,?,?,?,?)",
            params![
                p,
                s,
                id.as_str(),
                counter(updated.cursor().get())?,
                kind,
                body
            ],
        )
        .map_err(sql)?;
    }
    Ok(())
}

pub(super) fn next(
    db: &Connection,
    owner: &Owner,
    id: &ExecutionId,
    cursor: Cursor,
) -> ResultOf<Option<(Cursor, Observation)>> {
    let end = load(db, owner, id)?.cursor();
    if cursor == end {
        return Ok(None);
    }
    if cursor.get() > end.get() {
        return Err(StoreError::Conflict);
    }
    let position = cursor.get().checked_add(1).ok_or(StoreError::Corrupt)?;
    let (kind, body) = db.query_row(
        "SELECT kind,body FROM observations WHERE principal=? AND scope=? AND execution=? AND position=?",
        params![owner.principal().as_str(),owner.scope().as_str(),id.as_str(),counter(position)?],
        |r| Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?)),
    ).optional().map_err(sql)?.ok_or(StoreError::Corrupt)?;
    let observation = match (kind.as_str(), body) {
        ("started", None) => Observation::Started,
        ("text", Some(text)) => {
            Observation::Text(Delta::new(text).map_err(|_| StoreError::Corrupt)?)
        }
        (other, None) => Observation::Terminal(outcome(other)?),
        _ => return Err(StoreError::Corrupt),
    };
    Ok(Some((Cursor::new(position), observation)))
}

pub(super) fn pending(
    db: &Connection,
    owner: &Owner,
    limit: NonZeroUsize,
) -> ResultOf<Vec<(ExecutionId, Snapshot)>> {
    let mut query = db
        .prepare(
            "SELECT execution FROM executions WHERE principal=? AND scope=?
         AND state IN ('admitted','active','cancelling') ORDER BY execution",
        )
        .map_err(sql)?;
    let mut rows = query
        .query(params![owner.principal().as_str(), owner.scope().as_str()])
        .map_err(sql)?;
    let mut work = Vec::new();
    while let Some(row) = rows.next().map_err(sql)? {
        if work.len() >= limit.get() {
            return Err(StoreError::Limit);
        }
        let id = ExecutionId::new(row.get::<_, String>(0).map_err(sql)?)
            .map_err(|_| StoreError::Corrupt)?;
        let snapshot = load(db, owner, &id)?;
        work.push((id, snapshot));
    }
    Ok(work)
}

pub(super) fn counter(value: u64) -> ResultOf<i64> {
    i64::try_from(value).map_err(|_| StoreError::Limit)
}
