use std::num::NonZeroUsize;

use north_runtime::{
    Change, Cursor, ExecutionId, Outcome, Owner, Revision, Snapshot, State, StoreError,
};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, QueryResult,
};

use crate::{ResultOf, bound, codec, consistent_read, database, identity, mutation, owner_keys};

pub(super) fn label(state: State) -> &'static str {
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

pub(super) fn outcome(kind: &str) -> ResultOf<Outcome> {
    match kind {
        "completed" => Ok(Outcome::Completed),
        "cancelled" => Ok(Outcome::Cancelled),
        "failed" => Ok(Outcome::Failed),
        "indeterminate" => Ok(Outcome::Indeterminate),
        _ => Err(StoreError::Corrupt),
    }
}

pub(super) fn state(kind: &str) -> ResultOf<State> {
    match kind {
        "admitted" => Ok(State::Admitted),
        "active" => Ok(State::Active),
        "cancelling" => Ok(State::Cancelling),
        other => outcome(other).map(State::Terminal),
    }
}

fn field<T: sea_orm::TryGetable>(row: &QueryResult, column: &str) -> ResultOf<T> {
    row.try_get("", column).map_err(|_| StoreError::Corrupt)
}

pub(super) fn payload(row: &QueryResult, column: &str, present: &str) -> ResultOf<Option<Vec<u8>>> {
    let data: Option<Vec<u8>> = field(row, column)?;
    if field::<bool>(row, present)? != data.is_some() {
        return Err(StoreError::Corrupt);
    }
    Ok(data)
}

pub(super) fn checked_tag(row: &QueryResult, column: &str) -> ResultOf<String> {
    field::<Option<String>>(row, column)?.ok_or(StoreError::Corrupt)
}

pub(super) async fn load(
    tx: &DatabaseTransaction,
    owner: &Owner,
    id: &ExecutionId,
) -> ResultOf<Snapshot> {
    load_with_policy(tx, owner, id)
        .await
        .map(|(snapshot, _)| snapshot)
}

async fn load_with_policy(
    tx: &DatabaseTransaction,
    owner: &Owner,
    id: &ExecutionId,
) -> ResultOf<(Snapshot, Option<north_runtime::RetentionPolicy>)> {
    let query = bound(
        tx.get_database_backend(),
        "SELECT e.revision,e.observation_cursor,e.result_contract,e.result_ttl,
         CASE WHEN octet_length(e.state) BETWEEN 1 AND 16 THEN e.state END AS state,
         e.usage_payload IS NOT NULL AS has_usage,
         CASE WHEN octet_length(e.usage_payload) BETWEEN 1 AND 98304 THEN e.usage_payload END AS usage_payload,
         o.position AS tail_position,
         CASE WHEN o.kind='inference' THEN octet_length(o.body) BETWEEN 1 AND 98304
              WHEN o.kind IS NULL THEN TRUE ELSE o.body IS NULL END AS valid_tail,
         CASE WHEN octet_length(o.kind) BETWEEN 1 AND 16 THEN o.kind END AS tail_kind
         FROM executions e LEFT JOIN observations o ON o.principal=e.principal
         AND o.scope=e.scope AND o.execution=e.execution AND o.position=e.observation_cursor
         WHERE e.principal=? AND e.scope=? AND e.execution=?",
        owner_keys(owner).into_iter().chain([identity(id.as_str())]),
    )?;
    let row = tx
        .query_one_raw(query)
        .await
        .map_err(database)?
        .ok_or(StoreError::Missing)?;
    Ok((decode_snapshot(&row)?, crate::retained::policy(&row)?))
}

fn decode_snapshot(row: &QueryResult) -> ResultOf<Snapshot> {
    let revision = unsigned(field(row, "revision")?)?;
    let cursor = unsigned(field(row, "observation_cursor")?)?;
    let state = state(&checked_tag(row, "state")?)?;
    let expected_tail = match state {
        State::Admitted => None,
        State::Active | State::Cancelling if cursor == 1 => Some("started"),
        State::Active | State::Cancelling => Some("inference"),
        State::Terminal(_) => Some(label(state)),
    };
    let tail: Option<String> = field(row, "tail_kind")?;
    let tail_position: Option<i64> = field(row, "tail_position")?;
    if !field::<bool>(row, "valid_tail")?
        || tail.as_deref() != expected_tail
        || tail_position.map(unsigned).transpose()? != expected_tail.map(|_| cursor)
    {
        return Err(StoreError::Corrupt);
    }
    let usage = match (state, payload(row, "usage_payload", "has_usage")?) {
        (State::Admitted, None) => norte_core::Usage::default(),
        (State::Admitted, Some(_)) | (_, None) => return Err(StoreError::Corrupt),
        (_, Some(bytes)) => codec::decode(&bytes)?,
    };
    Snapshot::restore(Revision::new(revision), Cursor::new(cursor), state, usage)
        .map_err(|_| StoreError::Corrupt)
}

pub(super) async fn snapshot(
    db: &DatabaseConnection,
    owner: &Owner,
    id: &ExecutionId,
) -> ResultOf<Snapshot> {
    let tx = consistent_read(db).await?;
    let snapshot = load(&tx, owner, id).await?;
    tx.commit().await.map_err(database)?;
    Ok(snapshot)
}

pub(super) async fn change(
    db: &DatabaseConnection,
    epoch: Option<&crate::owner::WriteEpoch>,
    owner: &Owner,
    id: &ExecutionId,
    expected: Revision,
    operation: Change,
) -> ResultOf<Snapshot> {
    let tx = mutation(db, epoch).await?;
    let (prior, policy) = load_with_policy(&tx, owner, id).await?;
    if prior.revision() != expected {
        return Err(StoreError::Conflict);
    }
    persist(tx, owner, id, prior, policy, operation).await
}

pub(super) async fn request_cancel(
    db: &DatabaseConnection,
    epoch: Option<&crate::owner::WriteEpoch>,
    owner: &Owner,
    id: &ExecutionId,
) -> ResultOf<Snapshot> {
    let tx = mutation(db, epoch).await?;
    let backend = tx.get_database_backend();
    if backend != DatabaseBackend::Sqlite {
        // Epoch protection alone permits other writers using the same epoch.
        // Serialize with their updates before loading the current snapshot.
        let row = bound(
            backend,
            "SELECT revision FROM executions WHERE principal=? AND scope=? AND execution=? FOR UPDATE",
            owner_keys(owner).into_iter().chain([identity(id.as_str())]),
        )?;
        tx.query_one_raw(row)
            .await
            .map_err(database)?
            .ok_or(StoreError::Missing)?;
    }
    let (prior, policy) = load_with_policy(&tx, owner, id).await?;
    if matches!(prior.state(), State::Cancelling | State::Terminal(_)) {
        tx.commit().await.map_err(database)?;
        return Ok(prior);
    }
    persist(tx, owner, id, prior, policy, Change::Cancel).await
}

async fn persist(
    tx: DatabaseTransaction,
    owner: &Owner,
    id: &ExecutionId,
    prior: Snapshot,
    policy: Option<north_runtime::RetentionPolicy>,
    operation: Change,
) -> ResultOf<Snapshot> {
    let (operation, result) = match operation {
        Change::CompleteWithResult(result)
            if prior.state() == State::Active && policy.is_some() =>
        {
            (Change::Settle(Outcome::Completed), Some(result))
        }
        Change::CompleteWithResult(_) => return Err(StoreError::Conflict),
        other => (other, None),
    };
    let encoded = if let Change::Observe(event) = &operation {
        if !matches!(prior.state(), State::Active | State::Cancelling) {
            return Err(StoreError::Conflict);
        }
        Some(codec::prepare(event)?)
    } else {
        None
    };
    let (updated, event) = prior.advance(operation).map_err(|_| StoreError::Conflict)?;
    compare_and_swap(&tx, owner, id, prior.revision(), &updated).await?;
    if let Some(policy) = policy.as_ref() {
        match (updated.state(), result.as_ref()) {
            (State::Terminal(Outcome::Completed), Some(result)) => {
                crate::retained::promote(&tx, owner, id, policy, result).await?;
            }
            (State::Terminal(Outcome::Completed), None) => return Err(StoreError::Conflict),
            (State::Terminal(_), None) => crate::retained::release(&tx, owner, id).await?,
            (_, None) => {}
            (_, Some(_)) => return Err(StoreError::Corrupt),
        }
    }
    if let Some(event) = event.as_ref() {
        crate::observe::append(&tx, owner, id, updated.cursor(), event, encoded).await?;
    }
    tx.commit().await.map_err(database)?;
    Ok(updated)
}

async fn compare_and_swap(
    tx: &DatabaseTransaction,
    owner: &Owner,
    id: &ExecutionId,
    expected: Revision,
    updated: &Snapshot,
) -> ResultOf<()> {
    let usage = codec::encode(updated.usage())?;
    if codec::decode::<norte_core::Usage>(&usage)? != *updated.usage() {
        return Err(StoreError::Corrupt);
    }
    let update = bound(
        tx.get_database_backend(),
        "UPDATE executions SET revision=?,observation_cursor=?,state=?,usage_payload=? WHERE principal=? AND scope=? AND execution=? AND revision=?",
        [
            counter(updated.revision().get())?.into(),
            counter(updated.cursor().get())?.into(),
            label(updated.state()).into(),
            usage.into(),
        ]
        .into_iter()
        .chain(owner_keys(owner))
        .chain([identity(id.as_str()), counter(expected.get())?.into()]),
    )?;
    match tx
        .execute_raw(update)
        .await
        .map_err(database)?
        .rows_affected()
    {
        1 => Ok(()),
        0 => Err(StoreError::Conflict),
        _ => Err(StoreError::Corrupt),
    }
}

pub(super) async fn pending(
    db: &DatabaseConnection,
    epoch: Option<&crate::owner::WriteEpoch>,
    owner: &Owner,
    bound_count: NonZeroUsize,
) -> ResultOf<Vec<(ExecutionId, Snapshot)>> {
    let tx = crate::recovery_read(db, epoch).await?;
    let row_limit = bound_count
        .get()
        .checked_add(1)
        .and_then(|limit| i64::try_from(limit).ok())
        .ok_or(StoreError::Limit)?;
    let query = bound(tx.get_database_backend(),
        "SELECT CASE WHEN octet_length(execution) BETWEEN 1 AND 256 THEN execution END AS execution
         FROM executions WHERE principal=? AND scope=? AND state NOT IN ('completed','failed','cancelled','indeterminate')
         ORDER BY execution LIMIT ?",
        owner_keys(owner).into_iter().chain([row_limit.into()]))?;
    let rows = tx.query_all_raw(query).await.map_err(database)?;
    if rows.len() > bound_count.get() {
        return Err(StoreError::Limit);
    }
    let mut snapshots = Vec::with_capacity(rows.len());
    for row in rows {
        let raw = String::from_utf8(field(&row, "execution")?).map_err(|_| StoreError::Corrupt)?;
        let id = ExecutionId::new(raw).map_err(|_| StoreError::Corrupt)?;
        let snapshot = load(&tx, owner, &id).await?;
        snapshots.push((id, snapshot));
    }
    tx.commit().await.map_err(database)?;
    Ok(snapshots)
}

pub(super) fn counter(value: u64) -> ResultOf<i64> {
    i64::try_from(value).map_err(|_| StoreError::Limit)
}

fn unsigned(value: i64) -> ResultOf<u64> {
    u64::try_from(value).map_err(|_| StoreError::Corrupt)
}
