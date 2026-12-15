//! Scoped read and the single fenced proof of first expiration.
use north_runtime::{
    EncodedResult, ExecutionId, Owner, RetainedResultStore, RetainedStatus, RetainedValue,
    SessionId, StoreError, UtcMillis,
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, QueryResult};

use super::{advance_floor, epoch, epoch_bytes, field, lock_quota, policy};
use crate::{
    Error, RelationalStore, ResultOf, bound, consistent_read, database, identity, mutation,
    owner_keys,
};

impl RetainedResultStore for RelationalStore {
    type Error = Error;

    async fn read_retained(
        &self,
        owner: &Owner,
        session: Option<&SessionId>,
        id: &ExecutionId,
    ) -> ResultOf<RetainedStatus> {
        self.read_result(owner, session, id, || {
            UtcMillis::try_from(std::time::SystemTime::now())
                .map_err(|_| StoreError::ClockUnavailable)
        })
        .await
    }
}

impl RelationalStore {
    async fn read_result(
        &self,
        owner: &Owner,
        session: Option<&SessionId>,
        id: &ExecutionId,
        clock: impl FnOnce() -> ResultOf<UtcMillis> + Send,
    ) -> ResultOf<RetainedStatus> {
        let tx = consistent_read(&self.db).await?;
        let guard = tx
            .query_one_raw(bound(
                tx.get_database_backend(),
                "SELECT observed_time FROM retained_result_quota WHERE singleton=1",
                [],
            )?)
            .await
            .map_err(database)?
            .ok_or(StoreError::Corrupt)?;
        let now = clock()?;
        let view = read(
            &tx,
            owner,
            session,
            id,
            epoch(&guard, "observed_time")?,
            now,
        )
        .await?;
        tx.commit().await.map_err(database)?;
        match view {
            View::Known(status) => Ok(status),
            View::ConfirmedExpiry(_) => Ok(RetainedStatus::Expired),
            View::FirstExpiry(proof) => self.confirm_expiry(owner, session, id, proof).await,
        }
    }
}

enum View {
    Known(RetainedStatus),
    ConfirmedExpiry(UtcMillis),
    FirstExpiry(ExpiryProof),
}

#[derive(Clone, Copy)]
struct ExpiryProof {
    deadline: UtcMillis,
    observed_at: UtcMillis,
}

impl RelationalStore {
    async fn confirm_expiry(
        &self,
        owner: &Owner,
        session: Option<&SessionId>,
        id: &ExecutionId,
        proof: ExpiryProof,
    ) -> ResultOf<RetainedStatus> {
        let tx = mutation(&self.db, self.epoch.as_ref()).await?;
        // Read only committed scoped rows; never request an execution lock
        // after the quota row. No writes, apart from the expiry proof.
        let floor = lock_quota(&tx).await?;
        let rechecked = read(&tx, owner, session, id, floor, proof.observed_at).await?;
        match rechecked {
            View::ConfirmedExpiry(deadline) if deadline == proof.deadline => {}
            View::FirstExpiry(confirmed) if confirmed.deadline == proof.deadline => {}
            _ => return Err(StoreError::Corrupt),
        }
        if floor.is_none_or(|floor| floor < proof.observed_at) {
            advance_floor(&tx, proof.observed_at).await?;
        }
        tx.commit().await.map_err(database)?;
        Ok(RetainedStatus::Expired)
    }
}

async fn read(
    tx: &DatabaseTransaction,
    owner: &Owner,
    session: Option<&SessionId>,
    id: &ExecutionId,
    floor: Option<UtcMillis>,
    now: UtcMillis,
) -> ResultOf<View> {
    let forward = floor.is_none_or(|floor| now >= floor);
    let query = bound(tx.get_database_backend(),
        "SELECT e.state,e.result_contract,e.result_ttl,e.result_expiry,r.slot,r.expires_at,
         COALESCE(octet_length(r.body)<=16384,FALSE) AS valid_body,
         CASE WHEN r.expires_at>? AND ?
              AND octet_length(r.body)<=16384 THEN r.body END AS result_body
         FROM executions e LEFT JOIN sessions s ON s.principal=e.principal AND s.scope=e.scope AND s.session=e.session
         LEFT JOIN retained_results r ON r.principal=e.principal AND r.scope=e.scope AND r.execution=e.execution
         WHERE e.principal=? AND e.scope=? AND e.execution=? AND e.receipt_scope=?
         AND (e.session IS NULL OR s.closed=?)",
        [epoch_bytes(now).into(),forward.into()].into_iter().chain(owner_keys(owner)).chain([
            identity(id.as_str()),identity(session.map_or("", SessionId::as_str)),false.into()
        ]),
    )?;
    let row = tx
        .query_one_raw(query)
        .await
        .map_err(database)?
        .ok_or(StoreError::Missing)?;
    decode(&row, now, floor)
}

fn decode(row: &QueryResult, now: UtcMillis, floor: Option<UtcMillis>) -> ResultOf<View> {
    let state: String = field(row, "state")?;
    let expiry = epoch(row, "result_expiry")?;
    let slot: Option<i64> = field(row, "slot")?;
    let body_expiry = epoch(row, "expires_at")?;
    let valid_body = field::<bool>(row, "valid_body")?;
    if slot.is_some_and(|slot| {
        usize::try_from(slot).map_or(true, |slot| {
            !(1..=north_runtime::MAX_RESULT_SLOTS).contains(&slot)
        })
    }) {
        return Err(StoreError::Corrupt);
    }
    let admitted = policy(row)?;
    let Some(expiry) = expiry else {
        return without_result(
            &state,
            slot,
            admitted.is_some(),
            body_expiry.is_some() || valid_body,
        );
    };
    let admitted = admitted.ok_or(StoreError::Corrupt)?;
    if state != "completed" || expiry.get().checked_sub(admitted.ttl().get()).is_none() {
        return Err(StoreError::Corrupt);
    }
    let reclaimed = match (slot, body_expiry, valid_body) {
        (Some(_), Some(at), true) if at == expiry => false,
        (None, None, false) => true,
        _ => return Err(StoreError::Corrupt),
    };
    if floor.is_some_and(|at| expiry <= at) {
        return Ok(View::ConfirmedExpiry(expiry));
    }
    if reclaimed {
        return Err(StoreError::Corrupt);
    }
    if floor.is_some_and(|at| now.get() < at.get()) {
        return Err(StoreError::ClockRollback);
    }
    if expiry.get() <= now.get() {
        return Ok(View::FirstExpiry(ExpiryProof {
            deadline: expiry,
            observed_at: now,
        }));
    }
    let body: Vec<u8> = field(row, "result_body")?;
    let result = EncodedResult::new(admitted.contract().clone(), body.into_boxed_slice())
        .map_err(|_| StoreError::Corrupt)?;
    Ok(View::Known(RetainedStatus::Ready(RetainedValue::new(
        result, expiry,
    ))))
}

fn without_result(
    state: &str,
    slot: Option<i64>,
    retained: bool,
    has_body: bool,
) -> ResultOf<View> {
    let pending = matches!(state, "admitted" | "active" | "cancelling");
    if has_body || slot.is_some() != (pending && retained) {
        return Err(StoreError::Corrupt);
    }
    if pending {
        return Ok(View::Known(RetainedStatus::Pending));
    }
    if crate::records::outcome(state)? == north_runtime::Outcome::Completed && retained {
        return Err(StoreError::Corrupt);
    }
    Ok(View::Known(RetainedStatus::Absent))
}

#[cfg(test)]
mod clock_conformance;
#[cfg(test)]
pub(crate) use clock_conformance::verify_clock_floor;
