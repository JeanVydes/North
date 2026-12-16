//! Result reservations live in the same transaction as admission and settlement.
mod read;

use std::collections::BTreeSet;

use north_runtime::{
    EncodedResult, ExecutionId, Owner, ResultContract, ResultTtl, RetentionPolicy, StoreError,
    UtcMillis,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction, QueryResult};

use crate::{ResultOf, bound, database, identity, owner_keys};

// These are facts of the sealed v5 format, not runtime-level limits. The
// maximum is implicit in its storage format and compared in every receipt.
pub(crate) const V5_MAX_BYTES: std::num::NonZeroUsize =
    std::num::NonZeroUsize::MIN.saturating_add(16_383);
const V5_MAX_TTL_MS: u64 = 86_400_000;
pub(crate) const V5_OWNER_SLOTS: usize = 64;
const V5_TOTAL_SLOTS: usize = 128;

pub(super) fn validate_fresh(policy: &RetentionPolicy) -> ResultOf<()> {
    if policy.max_encoded_bytes() != V5_MAX_BYTES || policy.ttl().get() > V5_MAX_TTL_MS {
        return Err(StoreError::Limit);
    }
    Ok(())
}

pub(super) fn policy(row: &QueryResult) -> ResultOf<Option<RetentionPolicy>> {
    let contract: Option<Vec<u8>> = field(row, "result_contract")?;
    let ttl: Option<i64> = field(row, "result_ttl")?;
    match (contract, ttl) {
        (None, None) => Ok(None),
        (Some(contract), Some(ttl)) => {
            let contract = String::from_utf8(contract).map_err(|_| StoreError::Corrupt)?;
            let contract = ResultContract::parse(contract).map_err(|_| StoreError::Corrupt)?;
            let ttl = u64::try_from(ttl).map_err(|_| StoreError::Corrupt)?;
            let ttl = ResultTtl::new(ttl).map_err(|_| StoreError::Corrupt)?;
            if ttl.get() > V5_MAX_TTL_MS {
                return Err(StoreError::Corrupt);
            }
            Ok(Some(RetentionPolicy::new(contract, ttl, V5_MAX_BYTES)))
        }
        _ => Err(StoreError::Corrupt),
    }
}

pub(super) async fn reserve(
    tx: &DatabaseTransaction,
    owner: &Owner,
    execution: &ExecutionId,
    policy: &RetentionPolicy,
) -> ResultOf<()> {
    let floor = lock_quota(tx).await?;
    let now = trusted_now(floor)?;
    policy
        .ttl()
        .expires_at(now)
        .map_err(|_| StoreError::ClockUnavailable)?;
    let backend = tx.get_database_backend();
    tx.execute_raw(bound(
        backend,
        "DELETE FROM retained_results WHERE expires_at<=?",
        [epoch_bytes(now).into()],
    )?)
    .await
    .map_err(database)?;
    let slot = free_slot(tx, owner).await?;
    let reserved = tx
        .execute_raw(bound(
            backend,
            "INSERT INTO retained_results(slot,principal,scope,execution) VALUES (?,?,?,?)",
            [slot.into()]
                .into_iter()
                .chain(owner_keys(owner))
                .chain([identity(execution.as_str())]),
        )?)
        .await
        .map_err(database)?;
    expect_one(&reserved)?;
    advance_floor(tx, now).await
}

async fn free_slot(tx: &DatabaseTransaction, owner: &Owner) -> ResultOf<i64> {
    let backend = tx.get_database_backend();
    let total_slots = i64::try_from(V5_TOTAL_SLOTS).map_err(|_| StoreError::Corrupt)?;
    let fetch = total_slots.checked_add(1).ok_or(StoreError::Corrupt)?;
    let rows = tx
        .query_all_raw(bound(
            backend,
            "SELECT slot,principal=? AND scope=? AS owned FROM retained_results LIMIT ?",
            owner_keys(owner).into_iter().chain([fetch.into()]),
        )?)
        .await
        .map_err(database)?;
    let mut taken = BTreeSet::new();
    let mut partition_count = 0usize;
    for row in &rows {
        let slot = field(row, "slot")?;
        if !(1..=total_slots).contains(&slot) || !taken.insert(slot) {
            return Err(StoreError::Corrupt);
        }
        if field::<bool>(row, "owned")? {
            partition_count = partition_count.checked_add(1).ok_or(StoreError::Corrupt)?;
        }
    }
    match partition_count.cmp(&V5_OWNER_SLOTS) {
        std::cmp::Ordering::Greater => return Err(StoreError::Corrupt),
        std::cmp::Ordering::Equal => return Err(StoreError::ResultCapacity),
        std::cmp::Ordering::Less => {}
    }
    (1..=total_slots)
        .find(|slot| !taken.contains(slot))
        .ok_or(StoreError::ResultCapacity)
}

pub(super) async fn promote(
    tx: &DatabaseTransaction,
    owner: &Owner,
    execution: &ExecutionId,
    admitted: &RetentionPolicy,
    result: &EncodedResult,
) -> ResultOf<()> {
    if !admitted.accepts(result) {
        return Err(StoreError::Conflict);
    }
    let floor = lock_quota(tx).await?;
    let now = trusted_now(floor)?;
    let expiry = admitted
        .ttl()
        .expires_at(now)
        .map_err(|_| StoreError::ClockUnavailable)?;
    let backend = tx.get_database_backend();
    let stored = tx.execute_raw(bound(
        backend,
        "UPDATE retained_results SET expires_at=?,body=? WHERE principal=? AND scope=? AND execution=? AND expires_at IS NULL AND body IS NULL",
        [epoch_bytes(expiry).into(), result.bytes().to_vec().into()]
            .into_iter().chain(owner_keys(owner)).chain([identity(execution.as_str())]),
    )?).await.map_err(database)?;
    expect_one(&stored)?;
    let marked = tx.execute_raw(bound(
        backend,
        "UPDATE executions SET result_expiry=? WHERE principal=? AND scope=? AND execution=? AND state='completed' AND result_expiry IS NULL",
        [epoch_bytes(expiry).into()].into_iter().chain(owner_keys(owner)).chain([identity(execution.as_str())]),
    )?).await.map_err(database)?;
    expect_one(&marked)?;
    advance_floor(tx, now).await
}

pub(super) async fn release(
    tx: &DatabaseTransaction,
    owner: &Owner,
    execution: &ExecutionId,
) -> ResultOf<()> {
    let _floor = lock_quota(tx).await?;
    let deleted = tx.execute_raw(bound(
        tx.get_database_backend(),
        "DELETE FROM retained_results WHERE principal=? AND scope=? AND execution=? AND expires_at IS NULL AND body IS NULL",
        owner_keys(owner).into_iter().chain([identity(execution.as_str())]),
    )?).await.map_err(database)?;
    expect_one(&deleted)
}

async fn lock_quota(tx: &DatabaseTransaction) -> ResultOf<Option<UtcMillis>> {
    let backend = tx.get_database_backend();
    let sql = match backend {
        DatabaseBackend::Sqlite => {
            "SELECT observed_time FROM retained_result_quota WHERE singleton=1"
        }
        _ => "SELECT observed_time FROM retained_result_quota WHERE singleton=1 FOR UPDATE",
    };
    // Always acquire after the remote physical owner and this execution's
    // row. Reclaim touches child result rows, never another execution.
    let guard = tx
        .query_one_raw(bound(backend, sql, [])?)
        .await
        .map_err(database)?
        .ok_or(StoreError::Corrupt)?;
    epoch(&guard, "observed_time")
}

async fn advance_floor(tx: &DatabaseTransaction, at: UtcMillis) -> ResultOf<()> {
    let encoded = epoch_bytes(at);
    tx.execute_raw(bound(
        tx.get_database_backend(),
        "UPDATE retained_result_quota SET observed_time=? WHERE singleton=1 AND (observed_time IS NULL OR observed_time<?)",
        [encoded.clone().into(), encoded.into()],
    )?).await.map_err(database)?;
    Ok(())
}

fn trusted_now(floor: Option<UtcMillis>) -> ResultOf<UtcMillis> {
    let now = UtcMillis::try_from(std::time::SystemTime::now())
        .map_err(|_| StoreError::ClockUnavailable)?;
    if floor.is_some_and(|floor| floor.get() > now.get()) {
        return Err(StoreError::ClockRollback);
    }
    Ok(now)
}

fn expect_one(mutation: &sea_orm::ExecResult) -> ResultOf<()> {
    if mutation.rows_affected() == 1 {
        Ok(())
    } else {
        Err(StoreError::Corrupt)
    }
}

fn epoch_bytes(at: UtcMillis) -> Vec<u8> {
    at.get().to_be_bytes().to_vec()
}

fn epoch(row: &QueryResult, name: &str) -> ResultOf<Option<UtcMillis>> {
    let bytes: Option<Vec<u8>> = field(row, name)?;
    bytes
        .map(|bytes| {
            let fixed = bytes
                .as_slice()
                .try_into()
                .map_err(|_| StoreError::Corrupt)?;
            Ok(UtcMillis::from_unix_millis(u64::from_be_bytes(fixed)))
        })
        .transpose()
}

fn field<T: sea_orm::TryGetable>(row: &QueryResult, name: &str) -> ResultOf<T> {
    row.try_get("", name).map_err(|_| StoreError::Corrupt)
}

#[cfg(test)]
pub(crate) use read::verify_clock_floor;
