//! Fenced admission, classification and settlement. Reserved is never a host dispatch grant.
use super::{Backing, Journal, ResultOf, bridge, codec, invalid, sql};
use raep_ports::{
    DurableAdmission, DurableStorageError, OperationIntent, OperationReservation, PendingSubmission,
};
use raep_types::{ResourceRef, Response};
use rusqlite::{Connection, Row, params, types::ValueRef};

mod expiry;
mod inputs;
mod tests;

pub(super) const MAX_OPERATIONS: usize = 128;

/// Bound all receipts before a recovery phase changes any in-flight state.
pub(super) fn check_bound(tx: &Connection, key: [&str; 3], max: usize) -> ResultOf<()> {
    let count = operation_count(tx, key)?;
    if count > max.min(MAX_OPERATIONS) {
        return Err(DurableStorageError::RecoveryLimit {
            max: max.min(MAX_OPERATIONS),
        });
    }
    Ok(())
}

fn operation_count(tx: &Connection, key: [&str; 3]) -> ResultOf<usize> {
    let count: i64 = tx
        .query_row(
            "SELECT count(*) FROM operations WHERE principal=? AND scope=? AND session=?",
            key,
            |row| row.get(0),
        )
        .map_err(|e| sql(&e))?;
    usize::try_from(count).map_err(|_| invalid("invalid operation count"))
}

/// Count only unsettled submissions here; `pending_work` does not limit
/// finished receipts, whereas recover checks every record separately.
pub(super) fn prepared(
    tx: &Connection,
    key: [&str; 3],
    max: usize,
) -> ResultOf<Vec<PendingSubmission>> {
    let count = inputs::count(tx, key)?;
    if count > max.min(MAX_OPERATIONS) {
        return Err(DurableStorageError::RecoveryLimit {
            max: max.min(MAX_OPERATIONS),
        });
    }
    inputs::load(tx, key, count)
}

mod settlement;
use settlement::kind::Kind;

impl Journal {
    /// The namespace encloses the structural operation identity. The session
    /// is checked, not part of the lookup key: reassignment must conflict.
    pub(in crate::store) fn reserve_operation(
        &self,
        reservation: &OperationReservation,
        token: u64,
    ) -> ResultOf<DurableAdmission> {
        self.fenced(&reservation.session, token, |tx| {
            let kind = Kind::of(&reservation.intent);
            if reservation.retention_millis <= 0 || reservation.now_millis < 0 {
                return Err(invalid("invalid receipt time"));
            }
            let key = codec::encode_record(&reservation.key)?;
            expiry::expire(tx, self, reservation)?;
            if let Some(found) = self.lookup_operation(tx, reservation, &kind, &key)? {
                return Ok(found);
            }
            if matches!(reservation.key.resource(),
                ResourceRef::Session(id) if id != &reservation.session)
            {
                return Ok(DurableAdmission::Conflict);
            }
            if !reservation.allow_effect {
                return Ok(DurableAdmission::EffectLimit);
            }
            let admission = self.insert_operation(tx, reservation, &kind, &key)?;
            if let Backing::Shared { binding, .. } = &self.backing
                && matches!(kind, Kind::Submission)
                && admission == DurableAdmission::Reserved
            {
                bridge::reserve(tx, &self.namespace, reservation, binding, token)?;
            }
            Ok(admission)
        })
    }

    fn lookup_operation(
        &self,
        tx: &Connection,
        request: &OperationReservation,
        kind: &Kind,
        key: &[u8],
    ) -> ResultOf<Option<DurableAdmission>> {
        let [p, s, session] = self.key(&request.session);
        let mut query = tx
            .prepare(
                "SELECT o.session,o.fingerprint,o.kind,o.state,o.outcome,p.input,o.intent_ref
             FROM operations o LEFT JOIN prepared_submissions p USING(principal,scope,op_key)
             WHERE o.principal=? AND o.scope=? AND o.op_key=?",
            )
            .map_err(|e| sql(&e))?;
        let mut rows = query.query(params![p, s, key]).map_err(|e| sql(&e))?;
        let Some(row) = rows.next().map_err(|e| sql(&e))? else {
            return Ok(None);
        };
        let found = classify(row, request, kind)?;
        if let DurableAdmission::Replayed { outcome } = &found
            && matches!(self.backing, Backing::Shared { .. })
            && matches!(kind, Kind::Submission)
        {
            bridge::check_settlement(
                tx,
                &self.namespace,
                &request.session,
                &request.key,
                &request.fingerprint,
                outcome,
            )?;
        }
        if found != DurableAdmission::Indeterminate
            || !request.retry_with_stable_key
            || matches!(kind, Kind::Interaction(_))
        {
            return Ok(Some(found));
        }
        if !request.allow_effect {
            return Ok(Some(DurableAdmission::EffectLimit));
        }
        // Reclaim protocol reconciliation only; keep the original input and
        // negotiation even when the caller has a different capability offer.
        drop(rows);
        if matches!(self.backing, Backing::Shared { .. }) && matches!(kind, Kind::Submission) {
            bridge::seal_one(tx, &self.namespace, &request.session, &request.key)?;
        }
        let changed = tx
            .execute(
                "UPDATE operations SET state='in_flight'
             WHERE principal=? AND scope=? AND session=? AND op_key=? AND state='indeterminate'",
                params![p, s, session, key],
            )
            .map_err(|e| sql(&e))?;
        if changed != 1 {
            return Err(invalid("lost operation reservation"));
        }
        Ok(Some(DurableAdmission::Reserved))
    }

    fn insert_operation(
        &self,
        tx: &Connection,
        request: &OperationReservation,
        kind: &Kind,
        key: &[u8],
    ) -> ResultOf<DurableAdmission> {
        let [p, s, session] = self.key(&request.session);
        if operation_count(tx, [p, s, session])? >= MAX_OPERATIONS {
            return Err(DurableStorageError::Capacity {
                max: MAX_OPERATIONS,
            });
        }
        if matches!(kind, Kind::Interaction(_))
            && let Err(denial) = super::interactions::claim(tx, [p, s, session], request)?
        {
            return Ok(DurableAdmission::InteractionDenied(denial));
        }
        tx.execute(
            "INSERT INTO operations(principal,scope,session,op_key,fingerprint,state,kind,intent_ref)
             VALUES(?,?,?,?,?,'in_flight',?,?)",
            params![
                p,
                s,
                session,
                key,
                request.fingerprint.as_bytes().as_slice(),
                kind.name(),kind.reference()?
            ],
        )
        .map_err(|e| sql(&e))?;
        if let OperationIntent::Submission { input, negotiated } = &request.intent {
            inputs::insert(tx, [p, s], key, request, input, negotiated)?;
        }
        Ok(DurableAdmission::Reserved)
    }
}

fn same_identity(row: &Row<'_>, request: &OperationReservation, kind: &Kind) -> ResultOf<bool> {
    let session = row.get_ref(0).map_err(|e| sql(&e))?;
    let fingerprint = row.get_ref(1).map_err(|e| sql(&e))?;
    let stored_kind = row.get_ref(2).map_err(|e| sql(&e))?;
    Ok(
        session.as_str().map_err(|_| invalid("invalid session"))? == request.session.as_str()
            && fingerprint
                .as_blob()
                .map_err(|_| invalid("invalid fingerprint"))?
                == request.fingerprint.as_bytes()
            && &Kind::read(stored_kind, row.get_ref(6).map_err(|e| sql(&e))?)? == kind,
    )
}

fn classify(
    row: &Row<'_>,
    request: &OperationReservation,
    kind: &Kind,
) -> ResultOf<DurableAdmission> {
    if !same_identity(row, request, kind)? {
        return Ok(DurableAdmission::Conflict);
    }
    let state = row.get_ref(3).map_err(|e| sql(&e))?;
    let outcome = row.get_ref(4).map_err(|e| sql(&e))?;
    let input = row.get_ref(5).map_err(|e| sql(&e))?;
    let state = state
        .as_str()
        .map_err(|_| invalid("invalid reservation state"))?;
    match state {
        "terminal" if input == ValueRef::Null => {
            let response =
                codec::decode_record(outcome.as_blob().map_err(|_| invalid("missing outcome"))?)?;
            kind.validate(&response, &request.session)?;
            Ok(DurableAdmission::Replayed {
                outcome: Box::new(response),
            })
        }
        "in_flight" | "indeterminate" if outcome == ValueRef::Null => {
            if !inputs::matches(input, request)? {
                return Ok(DurableAdmission::Conflict);
            }
            if state == "in_flight" {
                Ok(DurableAdmission::InFlight)
            } else {
                Ok(DurableAdmission::Indeterminate)
            }
        }
        _ => Err(invalid("inconsistent operation state")),
    }
}

/// Called inside the host's guarded admission transaction, not as a
/// preflight. A stale context cannot confer authority to start or replay.
pub(in super::super) fn check_active_submission(
    db: &Connection,
    owner: &north_runtime::Owner,
    id: &raep_types::SessionId,
    ctx: &raep_ports::InvocationContext,
) -> ResultOf<()> {
    let mut query = db
        .prepare(
            "SELECT i.input FROM operations o
         JOIN prepared_submissions i USING(principal,scope,op_key)
         WHERE o.principal=? AND o.scope=? AND o.session=? AND o.op_key=?
           AND o.fingerprint=? AND o.kind='submission' AND o.state='in_flight'",
        )
        .map_err(|e| sql(&e))?;
    let mut rows = query
        .query(params![
            owner.principal().as_str(),
            owner.scope().as_str(),
            id.as_str(),
            codec::encode_record(ctx.key())?,
            ctx.fingerprint().as_bytes().as_slice()
        ])
        .map_err(|e| sql(&e))?;
    let row = rows
        .next()
        .map_err(|e| sql(&e))?
        .ok_or_else(|| invalid("missing active submission"))?;
    let pending = inputs::checked(
        row.get_ref(0).map_err(|e| sql(&e))?,
        id,
        ctx.key(),
        ctx.fingerprint(),
    )?;
    if &pending.negotiated != ctx.negotiated() {
        return Err(invalid("changed negotiated capabilities"));
    }
    Ok(())
}
