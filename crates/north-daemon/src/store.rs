//! Synchronous transactional storage for one daemon's domain state.
//! Only called on blocking workers. RAEP delivery and ACK state live elsewhere.
use std::{num::NonZeroUsize, sync::Mutex};

use north_runtime::{
    Admission, Change, Cursor, ExecutionId, Fingerprint, Observation, Owner, RequestKey, Revision,
    SessionId, Snapshot, Store, StoreError, Stored, Submission,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

#[cfg(test)]
mod journal_fixture;
mod records;
mod schema;
#[cfg(test)]
mod tests;

/// Exclusive cooperative lease lives at least as long as the connection.
pub(crate) struct SqliteStore {
    connection: Mutex<Connection>,
    // Declaration order keeps the lease alive through connection destruction.
    _lease: schema::DatabaseLease,
}

/// Diagnostics never display prompts, results, or scoped identifiers.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("storage I/O failed")]
    Io(#[from] std::io::Error),
    #[error("cannot acquire exclusive database lease")]
    Lease(#[from] std::fs::TryLockError),
    #[error("unsupported or incomplete storage schema")]
    Incompatible,
    #[error("database must be an absolute private regular file")]
    InvalidPath,
    #[error("database operation failed")]
    Sql(#[from] rusqlite::Error),
    #[error("storage worker failed")]
    Poisoned,
}

type ResultOf<T> = Stored<T, Error>;

fn sql(error: rusqlite::Error) -> StoreError<Error> {
    StoreError::Backend(Error::Sql(error))
}

impl SqliteStore {
    /// RAEP already proved membership in the authenticated attachment. The
    /// parent is immutable. Order this read against close at the first SELECT;
    /// state and usage come from that same snapshot, never from observation bodies.
    pub(crate) fn open_session_snapshot(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
    ) -> ResultOf<Snapshot> {
        self.transaction(TransactionBehavior::Deferred, |db| {
            if open_parent(db, owner, execution)?.is_none() {
                return Err(StoreError::Missing);
            }
            records::load(db, owner, execution)
        })
    }

    fn transaction<T>(
        &self,
        behavior: TransactionBehavior,
        body: impl FnOnce(&Connection) -> ResultOf<T>,
    ) -> ResultOf<T> {
        let mut db = self
            .connection
            .lock()
            .map_err(|_| StoreError::Backend(Error::Poisoned))?;
        let tx = db.transaction_with_behavior(behavior).map_err(sql)?;
        let result = body(&tx)?;
        tx.commit().map_err(sql)?;
        Ok(result)
    }
}

fn open_parent(
    db: &Connection,
    owner: &Owner,
    execution: &ExecutionId,
) -> ResultOf<Option<SessionId>> {
    let parent: Option<String> = db
        .query_row(
            "SELECT e.session FROM executions e
         JOIN sessions s USING(principal, scope, session)
         WHERE e.principal=? AND e.scope=? AND e.execution=? AND s.closed=0",
            params![
                owner.principal().as_str(),
                owner.scope().as_str(),
                execution.as_str()
            ],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql)?;
    parent
        .map(SessionId::new)
        .transpose()
        .map_err(|_| StoreError::Corrupt)
}

fn exists(db: &Connection, owner: &Owner, session: &SessionId) -> ResultOf<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE principal=?1 AND scope=?2 AND session=?3 AND closed=0)",
        params![owner.principal().as_str(), owner.scope().as_str(), session.as_str()],
        |r| r.get(0),
    ).map_err(sql)
}

/// Resolve a receipt in the caller's transaction. Only admission holds a
/// write reservation and may act on absence; a read never grants dispatch.
fn lookup(
    db: &Connection,
    owner: &Owner,
    submission: &Submission,
) -> ResultOf<Option<ExecutionId>> {
    if let Some(session) = submission.session()
        && !exists(db, owner, session)?
    {
        return Err(StoreError::Missing);
    }
    let row = db
        .query_row(
            "SELECT execution,fingerprint FROM executions WHERE principal=? AND scope=?
         AND ifnull(session,'')=ifnull(?,'') AND request=?",
            params![
                owner.principal().as_str(),
                owner.scope().as_str(),
                submission.session().map(SessionId::as_str),
                submission.key().as_str()
            ],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(sql)?;
    let Some((id, fingerprint)) = row else {
        return Ok(None);
    };
    if fingerprint != submission.fingerprint().as_str() {
        return Err(StoreError::Conflict);
    }
    let execution = ExecutionId::new(id).map_err(|_| StoreError::Corrupt)?;
    records::load(db, owner, &execution)?;
    Ok(Some(execution))
}

impl Store for SqliteStore {
    type Error = Error;

    fn create(
        &self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
    ) -> ResultOf<SessionId> {
        self.transaction(TransactionBehavior::Immediate, |db| {
            let p = owner.principal().as_str();
            let s = owner.scope().as_str();
            let previous = db.query_row(
                "SELECT session,fingerprint,closed FROM sessions WHERE principal=? AND scope=? AND request=?",
                params![p,s,key.as_str()],
                |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,bool>(2)?)),
            ).optional().map_err(sql)?;
            if let Some((id, fp, closed)) = previous {
                if closed || fp != fingerprint.as_str() {
                    return Err(StoreError::Conflict);
                }
                return SessionId::new(id).map_err(|_| StoreError::Corrupt);
            }
            let inserted = db.execute(
                "INSERT INTO sessions VALUES (?,?,?,?,?,0) ON CONFLICT DO NOTHING",
                params![p,s,session.as_str(),key.as_str(),fingerprint.as_str()],
            ).map_err(sql)?;
            if inserted != 1 { return Err(StoreError::Conflict); }
            Ok(session.clone())
        })
    }

    fn exists(&self, owner: &Owner, session: &SessionId) -> ResultOf<bool> {
        self.transaction(TransactionBehavior::Deferred, |db| {
            exists(db, owner, session)
        })
    }

    fn close(&self, owner: &Owner, session: &SessionId) -> ResultOf<()> {
        self.transaction(TransactionBehavior::Immediate, |db| {
            let identity = params![
                owner.principal().as_str(),
                owner.scope().as_str(),
                session.as_str()
            ];
            let busy: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM executions WHERE principal=? AND scope=? AND session=?
                 AND state IN ('admitted','active','cancelling'))",
                identity, |r| r.get(0),
            ).map_err(sql)?;
            if busy {
                return Err(StoreError::Conflict);
            }
            let updated = db
                .execute(
                    "UPDATE sessions SET closed=1 WHERE principal=? AND scope=? AND session=?",
                    identity,
                )
                .map_err(sql)?;
            if updated == 0 {
                return Err(StoreError::Missing);
            }
            Ok(())
        })
    }

    fn belongs_to_session(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
        session: &SessionId,
    ) -> ResultOf<bool> {
        self.transaction(TransactionBehavior::Deferred, |db| {
            Ok(open_parent(db, owner, execution)?.as_ref() == Some(session))
        })
    }

    fn receipt(&self, owner: &Owner, submission: &Submission) -> ResultOf<Option<ExecutionId>> {
        self.transaction(TransactionBehavior::Deferred, |db| {
            lookup(db, owner, submission)
        })
    }

    fn admit(&self, owner: &Owner, submission: &Submission) -> ResultOf<Admission> {
        self.transaction(TransactionBehavior::Immediate, |db| {
            if let Some(execution) = lookup(db, owner, submission)? {
                return Ok(Admission::Replay(execution));
            }
            let p = owner.principal().as_str();
            let s = owner.scope().as_str();
            let session = submission.session().map(SessionId::as_str);
            let key = submission.key().as_str();
            let fp = submission.fingerprint().as_str();
            let first = Snapshot::admitted();
            let inserted = db.execute(
                "INSERT INTO executions VALUES (?,?,?,?,?,?,?,?,'admitted',NULL,NULL) ON CONFLICT DO NOTHING",
                params![p,s,submission.execution().as_str(),session,key,fp,records::counter(first.revision().get())?,records::counter(first.cursor().get())?],
            ).map_err(sql)?;
            if inserted != 1 { return Err(StoreError::Conflict); }
            Ok(Admission::Fresh(submission.execution().clone()))
        })
    }

    fn snapshot(&self, owner: &Owner, execution: &ExecutionId) -> ResultOf<Snapshot> {
        self.transaction(TransactionBehavior::Deferred, |db| {
            records::load(db, owner, execution)
        })
    }

    fn change(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
        revision: Revision,
        change: Change,
    ) -> ResultOf<Snapshot> {
        self.transaction(TransactionBehavior::Immediate, |db| {
            let current = records::load(db, owner, execution)?;
            if current.revision() != revision {
                return Err(StoreError::Conflict);
            }
            let (updated, event) = current.advance(change).map_err(|_| StoreError::Conflict)?;
            records::commit(db, owner, execution, &updated, event)?;
            Ok(updated)
        })
    }

    fn next(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
        cursor: Cursor,
    ) -> ResultOf<Option<(Cursor, Observation)>> {
        self.transaction(TransactionBehavior::Deferred, |db| {
            records::next(db, owner, execution, cursor)
        })
    }

    fn pending(
        &self,
        owner: &Owner,
        limit: NonZeroUsize,
    ) -> ResultOf<Vec<(ExecutionId, Snapshot)>> {
        self.transaction(TransactionBehavior::Deferred, |db| {
            records::pending(db, owner, limit)
        })
    }
}
