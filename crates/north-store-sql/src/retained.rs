//! The result body is a bounded extension of the existing execution CAS.
use std::{collections::BTreeSet, num::NonZeroU64, time::SystemTime};

use north_runtime::{
    EncodedResult, ExecutionId, Owner, ResultContract, RetainedResultStore, RetainedStatus,
    SessionId, StoreError,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction, QueryResult};

use crate::{
    Error, RelationalStore, ResultOf, bound, consistent_read, database, identity, owner_keys,
};

const RESULT_SLOTS: i64 = 128;

pub(super) async fn commit(
    tx: &DatabaseTransaction,
    owner: &Owner,
    execution: &ExecutionId,
    result: &EncodedResult,
) -> ResultOf<()> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .ok_or(StoreError::Corrupt)?;
    let expiry = result.expires_at_unix_millis().get();
    if expiry <= now {
        return Err(StoreError::Conflict);
    }
    let slot = free_slot(tx, now).await?;
    let backend = tx.get_database_backend();
    let inserted = tx.execute_raw(bound(
        backend,
        "INSERT INTO retained_results(slot,principal,scope,execution,expires_at,contract,body) VALUES (?,?,?,?,?,?,?)",
        [slot.into()].into_iter().chain(owner_keys(owner)).chain([
            identity(execution.as_str()), epoch_bytes(expiry).into(), identity(result.contract().as_str()),
            result.bytes().to_vec().into(),
        ]),
    )?).await.map_err(database)?;
    let marked = tx.execute_raw(bound(
        backend,
        "UPDATE executions SET result_expiry=? WHERE principal=? AND scope=? AND execution=? AND state='completed' AND result_expiry IS NULL",
        [epoch_bytes(expiry).into()].into_iter().chain(owner_keys(owner)).chain([identity(execution.as_str())]),
    )?).await.map_err(database)?;
    if inserted.rows_affected() != 1 || marked.rows_affected() != 1 {
        return Err(StoreError::Corrupt);
    }
    Ok(())
}

async fn free_slot(tx: &DatabaseTransaction, now: u64) -> ResultOf<i64> {
    let backend = tx.get_database_backend();
    let guard = match backend {
        // The SQLite writer already holds BEGIN IMMEDIATE.
        DatabaseBackend::Sqlite => "SELECT 1 FROM retained_result_quota WHERE singleton=1",
        _ => "SELECT 1 FROM retained_result_quota WHERE singleton=1 FOR UPDATE",
    };
    // A persistent guard also serializes allocations into an empty table.
    // Acquire after the owner epoch and current execution CAS. Cleanup
    // deletes child rows only; it does not lock other executions. This
    // guard is held only until the SQL transaction commits or rolls back.
    if tx
        .query_one_raw(bound(backend, guard, [])?)
        .await
        .map_err(database)?
        .is_none()
    {
        return Err(StoreError::Corrupt);
    }
    tx.execute_raw(bound(
        backend,
        "DELETE FROM retained_results WHERE expires_at<=?",
        [epoch_bytes(now).into()],
    )?)
    .await
    .map_err(database)?;
    let rows = tx
        .query_all_raw(bound(
            backend,
            "SELECT slot FROM retained_results LIMIT 129",
            [],
        )?)
        .await
        .map_err(database)?;
    let taken: BTreeSet<i64> = rows
        .iter()
        .map(|row| field(row, "slot"))
        .collect::<ResultOf<_>>()?;
    if taken.iter().any(|slot| !(1..=RESULT_SLOTS).contains(slot)) {
        return Err(StoreError::Corrupt);
    }
    // The primary key and CHECK also enforce the physical slot ceiling.
    (1..=RESULT_SLOTS)
        .find(|slot| !taken.contains(slot))
        .ok_or(StoreError::ResultCapacity)
}

impl RetainedResultStore for RelationalStore {
    type Error = Error;

    async fn read_retained(
        &self,
        owner: &Owner,
        session: Option<&SessionId>,
        id: &ExecutionId,
        as_of_unix_millis: u64,
    ) -> ResultOf<RetainedStatus> {
        let at = as_of_unix_millis;
        let tx = consistent_read(&self.db).await?;
        let query = bound(tx.get_database_backend(),
            "SELECT e.state,e.result_expiry,r.expires_at,
             CASE WHEN r.expires_at>? AND octet_length(r.body)<=16384 THEN r.body END AS result_body,
             CASE WHEN r.expires_at>? AND octet_length(r.contract) BETWEEN 1 AND 256 THEN r.contract END AS result_contract
             FROM executions e LEFT JOIN sessions s ON s.principal=e.principal AND s.scope=e.scope AND s.session=e.session
             LEFT JOIN retained_results r ON r.principal=e.principal AND r.scope=e.scope AND r.execution=e.execution
             WHERE e.principal=? AND e.scope=? AND e.execution=? AND e.receipt_scope=?
             AND (e.session IS NULL OR s.closed=?)",
            [epoch_bytes(at).into(),epoch_bytes(at).into()].into_iter().chain(owner_keys(owner)).chain([
                identity(id.as_str()),identity(session.map_or("", SessionId::as_str)),false.into()
            ]),
        )?;
        let row = tx
            .query_one_raw(query)
            .await
            .map_err(database)?
            .ok_or(StoreError::Missing)?;
        let status = decode(&row, at)?;
        tx.commit().await.map_err(database)?;
        Ok(status)
    }
}

fn decode(row: &QueryResult, at: u64) -> ResultOf<RetainedStatus> {
    let state: String = field(row, "state")?;
    let expiry = epoch(row, "result_expiry")?;
    let body_expiry = epoch(row, "expires_at")?;
    let Some(expiry) = expiry else {
        if body_expiry.is_some() {
            return Err(StoreError::Corrupt);
        }
        return Ok(match state.as_str() {
            "admitted" | "active" | "cancelling" => RetainedStatus::Pending,
            other => {
                crate::records::outcome(other)?;
                RetainedStatus::Absent
            }
        });
    };
    if state != "completed" || body_expiry.is_some_and(|body_expiry| body_expiry != expiry) {
        return Err(StoreError::Corrupt);
    }
    if expiry.get() <= at {
        return Ok(RetainedStatus::Expired);
    }
    let contract =
        String::from_utf8(field(row, "result_contract")?).map_err(|_| StoreError::Corrupt)?;
    let contract = ResultContract::new(contract).map_err(|_| StoreError::Corrupt)?;
    let body: Vec<u8> = field(row, "result_body")?;
    let result = EncodedResult::new(contract, body.into_boxed_slice(), expiry)
        .map_err(|_| StoreError::Corrupt)?;
    Ok(RetainedStatus::Ready(result))
}

fn field<T: sea_orm::TryGetable>(row: &QueryResult, name: &str) -> ResultOf<T> {
    row.try_get("", name).map_err(|_| StoreError::Corrupt)
}

// A fixed-width big-endian BLOB/BYTEA/VARBINARY value sorts bytewise in the
// same order as the unsigned epoch. Zero is only used as a read boundary.
fn epoch_bytes(at: u64) -> Vec<u8> {
    at.to_be_bytes().to_vec()
}

fn epoch(row: &QueryResult, name: &str) -> ResultOf<Option<NonZeroU64>> {
    let bytes: Option<Vec<u8>> = field(row, name)?;
    bytes
        .map(|bytes| {
            let fixed = bytes
                .as_slice()
                .try_into()
                .map_err(|_| StoreError::Corrupt)?;
            NonZeroU64::new(u64::from_be_bytes(fixed)).ok_or(StoreError::Corrupt)
        })
        .transpose()
}
