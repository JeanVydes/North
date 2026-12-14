//! Exact transaction-local receipt and admission, without external effects.
use super::{ResultOf, exists, records, sql};
use north_runtime::{Admission, ExecutionId, Owner, SessionId, Snapshot, StoreError, Submission};
use rusqlite::{Connection, OptionalExtension, params};

/// Resolve a receipt in the caller's transaction. Only admission holds a
/// write reservation and may act on absence; a read never grants dispatch.
pub(super) fn lookup(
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

pub(super) fn insert_admitted(
    db: &Connection,
    owner: &Owner,
    submission: &Submission,
) -> ResultOf<Admission> {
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
    if inserted != 1 {
        return Err(StoreError::Conflict);
    }
    Ok(Admission::Fresh(submission.execution().clone()))
}
