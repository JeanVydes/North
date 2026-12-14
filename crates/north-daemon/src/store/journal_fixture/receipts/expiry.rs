//! Expiry follows RAEP's admission timestamp, not the independent lease clock.
//! An operation becoming terminal does not mean its execution has settled.

use super::super::events::pending;
use super::{
    Backing, Connection, MAX_OPERATIONS, OperationReservation, ResultOf, codec, invalid, params,
    sql,
};

/// Called only in the fenced reservation transaction. The clock may move
/// backwards: retain newer receipts, never reconstruct an already expired one.
pub(super) fn expire(
    tx: &Connection,
    journal: &super::Journal,
    request: &OperationReservation,
) -> ResultOf<()> {
    let cutoff = request
        .now_millis
        .checked_sub(request.retention_millis)
        .ok_or_else(|| invalid("invalid retention cutoff"))?;
    if cutoff <= 0 {
        return Ok(());
    }
    let key = journal.key(&request.session);
    let [principal, scope, session] = key;
    let standalone = matches!(journal.backing, Backing::Standalone(_));
    let removed = tx
        .execute(
            "DELETE FROM operations AS o
         WHERE principal=? AND scope=? AND session=?
           AND state='terminal' AND recorded_at < ? AND (? OR kind!='submission')
           AND NOT EXISTS (
             SELECT 1 FROM pending_executions AS p
             WHERE p.principal=o.principal AND p.scope=o.scope
               AND p.session=o.session AND p.op_key=o.op_key
           )",
            params![principal, scope, session, cutoff, standalone],
        )
        .map_err(|e| sql(&e))?;
    let rejected = if standalone {
        0
    } else {
        expire_rejected(tx, journal, &request.session, cutoff)?
    };
    if removed != 0 || rejected != 0 {
        // A damaged index column must not unpin a live receipt. On any
        // disagreement roll back the deletion before lookup or new writes.
        pending::list(tx, key, MAX_OPERATIONS)?;
    }
    Ok(())
}

// Accepted may outlive both pending work and the replay suffix. Replaying
// that receipt must never open another observation at the origin. Only a
// definitive rejection may expire, and its sealed marker remains separate.
fn expire_rejected(
    tx: &Connection,
    journal: &super::Journal,
    session: &raep_types::SessionId,
    cutoff: i64,
) -> ResultOf<usize> {
    let key = journal.key(session);
    let [p, s, id] = key;
    super::check_bound(tx, key, MAX_OPERATIONS)?;
    let mut query = tx
        .prepare(
            "SELECT op_key,outcome,fingerprint FROM operations AS o
         WHERE principal=? AND scope=? AND session=? AND kind='submission'
         AND state='terminal' AND recorded_at < ? AND NOT EXISTS(
             SELECT 1 FROM pending_executions AS pe WHERE pe.principal=o.principal
             AND pe.scope=o.scope AND pe.session=o.session AND pe.op_key=o.op_key)",
        )
        .map_err(|e| sql(&e))?;
    let mut rows = query
        .query(params![p, s, id, cutoff])
        .map_err(|e| sql(&e))?;
    let mut rejected = Vec::new();
    while let Some(row) = rows.next().map_err(|e| sql(&e))? {
        if let Some(op) = checked_rejection(tx, row, &journal.namespace, session)? {
            rejected.push(op);
        }
    }
    drop(rows);
    for op in &rejected {
        let count = tx
            .execute(
                "DELETE FROM operations WHERE principal=? AND scope=? AND session=? AND op_key=?",
                params![p, s, id, op],
            )
            .map_err(|e| sql(&e))?;
        if count != 1 {
            return Err(invalid("lost expired rejection"));
        }
    }
    Ok(rejected.len())
}

// A rejection may be the last surviving proof of exclusion. Never
// discard it unless the independent tombstone still proves no start.
fn checked_rejection(
    tx: &Connection,
    row: &rusqlite::Row<'_>,
    owner: &north_runtime::Owner,
    session: &raep_types::SessionId,
) -> ResultOf<Option<Vec<u8>>> {
    let blob = |n: usize| {
        row.get_ref(n)
            .map_err(|e| sql(&e))?
            .as_blob()
            .map_err(|_| invalid("invalid terminal receipt"))
    };
    let response: raep_types::Response = codec::decode_record(blob(1)?)?;
    super::Kind::Submission.validate(&response, session)?;
    if !matches!(response, raep_types::Response::Rejected(_)) {
        return Ok(None);
    }
    let key = codec::decode_record(blob(0)?)?;
    let fingerprint = raep_core::Fingerprint::new(
        blob(2)?
            .try_into()
            .map_err(|_| invalid("invalid fingerprint"))?,
    );
    super::bridge::check_settlement(tx, owner, session, &key, &fingerprint, &response)?;
    Ok(Some(blob(0)?.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::super::{tests::*, *};
    use raep_ports::DurableAdmission::*;
    use raep_types::{ExecutionAccepted, ExecutionId};

    #[test]
    fn pending_execution_pins_its_original_operation_across_restart() -> Check {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = database(&path)?;
        let mut request = submission("prompt".into())?;
        let token = db
            .acquire(request.session.as_str(), "holder", 10)?
            .fencing_token;
        reserve(&db, &request, token, &Reserved)?;
        let outcome = Response::Accepted(ExecutionAccepted {
            execution: ExecutionId::generate(),
        });
        db.settle_operation(
            &request.session,
            &request.key,
            &request.fingerprint,
            &outcome,
            1000,
            token,
        )?;
        drop(db);
        let db = database(&path)?;
        request.now_millis = i64::MAX;
        request.allow_effect = false;
        let replay = Replayed {
            outcome: Box::new(outcome),
        };
        reserve(&db, &request, token, &replay)?;
        corrupt_and_restore(&Connection::open(&path)?, &db, &request, token)?;
        reserve(&db, &request, token, &replay)?;
        Ok(())
    }

    fn corrupt_and_restore(
        raw: &Connection,
        db: &Journal,
        request: &OperationReservation,
        token: u64,
    ) -> Check {
        assert_eq!(
            raw.execute("UPDATE pending_executions SET op_key=X'00'", [])?,
            1
        );
        assert!(matches!(
            db.reserve_operation(request, token),
            Err(DurableStorageError::Integrity(_))
        ));
        assert_eq!(
            raw.execute(
                "UPDATE pending_executions SET op_key=?",
                [codec::encode_record(&request.key)?]
            )?,
            1
        );
        Ok(())
    }

    #[test]
    fn lease_time_and_foreign_session_cannot_age_out_a_receipt() -> Check {
        let dir = tempfile::tempdir()?;
        let db = database(&dir.path().join("db"))?;
        let mut request = command()?;
        let token = db
            .acquire(request.session.as_str(), "holder", 10)?
            .fencing_token;
        reserve(&db, &request, token, &Reserved)?;
        let outcome = Response::Closed(request.session.clone());
        db.settle_operation(
            &request.session,
            &request.key,
            &request.fingerprint,
            &outcome,
            1000,
            token,
        )?;
        let mut other = command()?;
        let second = db
            .acquire(other.session.as_str(), "holder", 10)?
            .fencing_token;
        other.now_millis = i64::MAX;
        reserve(&db, &other, second, &Reserved)?;
        reserve(&db, &other, second, &InFlight)?;
        db.advance_to(super::super::super::WallMillis(2000))?;
        request.now_millis = i64::MAX;
        assert!(
            matches!(db.reserve_operation(&request,token), Err(DurableStorageError::StaleOwner { fencing_token }) if fencing_token == token)
        );
        let token = db
            .acquire(request.session.as_str(), "next", 10)?
            .fencing_token;
        request.now_millis = 0;
        request.retention_millis = i64::MAX;
        let replay = Replayed {
            outcome: Box::new(outcome),
        };
        reserve(&db, &request, token, &replay)?;
        Ok(())
    }
}
