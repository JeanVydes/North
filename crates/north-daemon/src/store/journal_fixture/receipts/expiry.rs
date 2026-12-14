//! Expiry follows RAEP's admission timestamp, not the independent lease clock.
//! An operation becoming terminal does not mean its execution has settled.

use super::super::events::pending;
use super::{Connection, MAX_OPERATIONS, OperationReservation, ResultOf, invalid, params, sql};

/// Called only in the fenced reservation transaction. The clock may move
/// backwards: retain newer receipts, never reconstruct an already expired one.
pub(super) fn expire(
    tx: &Connection,
    key: [&str; 3],
    request: &OperationReservation,
) -> ResultOf<()> {
    let cutoff = request
        .now_millis
        .checked_sub(request.retention_millis)
        .ok_or_else(|| invalid("invalid retention cutoff"))?;
    if cutoff <= 0 {
        return Ok(());
    }
    let [principal, scope, session] = key;
    let removed = tx
        .execute(
            "DELETE FROM operations AS o
         WHERE principal=? AND scope=? AND session=?
           AND state='terminal' AND recorded_at < ?
           AND NOT EXISTS (
             SELECT 1 FROM pending_executions AS p
             WHERE p.principal=o.principal AND p.scope=o.scope
               AND p.session=o.session AND p.op_key=o.op_key
           )",
            params![principal, scope, session, cutoff],
        )
        .map_err(|e| sql(&e))?;
    if removed != 0 {
        // A damaged index column must not unpin a live receipt. On any
        // disagreement roll back the deletion before lookup or new writes.
        pending::list(tx, key, MAX_OPERATIONS)?;
    }
    Ok(())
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
