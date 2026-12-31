use north_runtime::{
    Fingerprint, Owner, RequestKey, SessionAgentBinding, SessionId, SessionKind, StoreError,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, Value};

use crate::{ResultOf, bound, consistent_read, database, identity, mutation, owner_keys, unique};

pub(super) async fn session_open(
    tx: &DatabaseTransaction,
    owner: &Owner,
    session: &SessionId,
    check: SessionCheck,
) -> ResultOf<Option<bool>> {
    let backend = tx.get_database_backend();
    let sql = match (backend, check) {
        (DatabaseBackend::Postgres | DatabaseBackend::MySql, SessionCheck::Lock) => {
            "SELECT closed FROM sessions WHERE principal=? AND scope=? AND session=? FOR UPDATE"
        }
        _ => "SELECT closed FROM sessions WHERE principal=? AND scope=? AND session=?",
    };
    tx.query_one_raw(bound(
        backend,
        sql,
        owner_keys(owner)
            .into_iter()
            .chain([identity(session.as_str())]),
    )?)
    .await
    .map_err(database)?
    .map(|row| {
        row.try_get::<bool>("", "closed")
            .map(|closed| !closed)
            .map_err(database)
    })
    .transpose()
}

pub(super) enum SessionCheck {
    Read,
    Lock,
}

/// Reads the session kind committed into the stored fingerprint.
///
/// # Errors
/// Returns a storage failure or `Corrupt` for invalid stored identity bytes.
pub(super) async fn session_kind(
    db: &DatabaseConnection,
    owner: &Owner,
    session: &SessionId,
) -> ResultOf<Option<SessionKind>> {
    let tx = consistent_read(db).await?;
    let query = bound(
        tx.get_database_backend(),
        "SELECT CASE WHEN octet_length(fingerprint) BETWEEN 1 AND 256 THEN fingerprint END AS fingerprint FROM sessions WHERE principal=? AND scope=? AND session=? AND closed=?",
        owner_keys(owner)
            .into_iter()
            .chain([identity(session.as_str()), false.into()]),
    )?;
    let Some(row) = tx.query_one_raw(query).await.map_err(database)? else {
        tx.commit().await.map_err(database)?;
        return Ok(None);
    };
    let bytes: Vec<u8> = row
        .try_get("", "fingerprint")
        .map_err(|_| StoreError::Corrupt)?;
    let raw = String::from_utf8(bytes).map_err(|_| StoreError::Corrupt)?;
    let fingerprint = Fingerprint::new(raw).map_err(|_| StoreError::Corrupt)?;
    tx.commit().await.map_err(database)?;
    Ok(SessionKind::from_bound(&fingerprint))
}

/// Reads the persisted agent-selection policy for an open owned session.
///
/// # Errors
/// Returns a storage failure or `Corrupt` for invalid stored policy bytes.
pub(super) async fn session_agent_policy(
    db: &DatabaseConnection,
    owner: &Owner,
    session: &SessionId,
) -> ResultOf<Option<SessionAgentBinding>> {
    let tx = consistent_read(db).await?;
    let query = bound(
        tx.get_database_backend(),
        "SELECT agent_policy FROM sessions WHERE principal=? AND scope=? AND session=? AND closed=?",
        owner_keys(owner)
            .into_iter()
            .chain([identity(session.as_str()), false.into()]),
    )?;
    let Some(row) = tx.query_one_raw(query).await.map_err(database)? else {
        tx.commit().await.map_err(database)?;
        return Ok(None);
    };
    let bytes: Option<Vec<u8>> = row
        .try_get("", "agent_policy")
        .map_err(|_| StoreError::Corrupt)?;
    tx.commit().await.map_err(database)?;
    bytes
        .map(|raw| {
            let text = String::from_utf8(raw).map_err(|_| StoreError::Corrupt)?;
            SessionAgentBinding::decode(&text).map_err(|_| StoreError::Corrupt)
        })
        .transpose()
}

fn encode_policy_value(policy: Option<&str>) -> Value {
    match policy {
        Some(text) => Value::Bytes(Some(text.as_bytes().to_vec())),
        None => Value::Bytes(None),
    }
}

async fn replay(
    tx: &DatabaseTransaction,
    owner: &Owner,
    key: &RequestKey,
    fingerprint: &Fingerprint,
    expected_policy: Option<&str>,
) -> ResultOf<Option<SessionId>> {
    let query = bound(
        tx.get_database_backend(),
        "SELECT CASE WHEN octet_length(session) BETWEEN 1 AND 256 THEN session END AS session,CASE WHEN octet_length(fingerprint) BETWEEN 1 AND 256 THEN fingerprint END AS fingerprint,agent_policy,closed FROM sessions WHERE principal=? AND scope=? AND request=?",
        owner_keys(owner)
            .into_iter()
            .chain([identity(key.as_str())]),
    )?;
    let Some(row) = tx.query_one_raw(query).await.map_err(database)? else {
        return Ok(None);
    };
    let actual: Vec<u8> = row
        .try_get("", "fingerprint")
        .map_err(|_| StoreError::Corrupt)?;
    let actual_policy: Option<Vec<u8>> = row
        .try_get("", "agent_policy")
        .map_err(|_| StoreError::Corrupt)?;
    let closed: bool = row.try_get("", "closed").map_err(database)?;
    let expected_bytes = expected_policy.map(str::as_bytes);
    if actual != fingerprint.as_str().as_bytes()
        || actual_policy.as_deref() != expected_bytes
        || closed
    {
        return Err(StoreError::Conflict);
    }
    let bytes: Vec<u8> = row
        .try_get("", "session")
        .map_err(|_| StoreError::Corrupt)?;
    let raw = String::from_utf8(bytes).map_err(|_| StoreError::Corrupt)?;
    SessionId::new(raw)
        .map(Some)
        .map_err(|_| StoreError::Corrupt)
}

pub(super) async fn create(
    db: &DatabaseConnection,
    epoch: Option<&crate::owner::WriteEpoch>,
    owner: &Owner,
    key: &RequestKey,
    fingerprint: &Fingerprint,
    session: &SessionId,
    policy: Option<&SessionAgentBinding>,
) -> ResultOf<SessionId> {
    let encoded = if let Some(policy) = policy {
        policy.validate().map_err(|_| StoreError::Conflict)?;
        Some(policy.encode())
    } else {
        None
    };
    let tx = mutation(db, epoch).await?;
    if let Some(id) = replay(&tx, owner, key, fingerprint, encoded.as_deref()).await? {
        tx.commit().await.map_err(database)?;
        return Ok(id);
    }
    let insert = bound(
        tx.get_database_backend(),
        "INSERT INTO sessions (principal,scope,session,request,fingerprint,agent_policy,closed) VALUES (?,?,?,?,?,?,?)",
        owner_keys(owner).into_iter().chain([
            identity(session.as_str()),
            identity(key.as_str()),
            identity(fingerprint.as_str()),
            encode_policy_value(encoded.as_deref()),
            false.into(),
        ]),
    )?;
    match tx.execute_raw(insert).await {
        Ok(row) if row.rows_affected() == 1 => {
            tx.commit().await.map_err(database)?;
            Ok(session.clone())
        }
        Ok(_) => Err(StoreError::Corrupt),
        Err(error) if unique(&error) => {
            tx.rollback().await.map_err(database)?;
            let check = consistent_read(db).await?;
            let id = replay(&check, owner, key, fingerprint, encoded.as_deref()).await?;
            check.commit().await.map_err(database)?;
            id.ok_or(StoreError::Conflict)
        }
        Err(error) => Err(database(error)),
    }
}

pub(super) async fn close(
    db: &DatabaseConnection,
    epoch: Option<&crate::owner::WriteEpoch>,
    owner: &Owner,
    session: &SessionId,
) -> ResultOf<()> {
    let tx = mutation(db, epoch).await?;
    let Some(open) = session_open(&tx, owner, session, SessionCheck::Lock).await? else {
        return Err(StoreError::Missing);
    };
    if open {
        let backend = tx.get_database_backend();
        let keys = || {
            owner_keys(owner)
                .into_iter()
                .chain([identity(session.as_str())])
        };
        let pending = bound(
            backend,
            "SELECT 1 AS pending FROM executions WHERE principal=? AND scope=? AND session=? AND state IN ('admitted','active','cancelling') LIMIT 1",
            keys(),
        )?;
        if tx.query_one_raw(pending).await.map_err(database)?.is_some() {
            return Err(StoreError::Conflict);
        }
        let update = bound(
            backend,
            "UPDATE sessions SET closed=? WHERE principal=? AND scope=? AND session=?",
            [true.into()].into_iter().chain(keys()),
        )?;
        if tx
            .execute_raw(update)
            .await
            .map_err(database)?
            .rows_affected()
            != 1
        {
            return Err(StoreError::Corrupt);
        }
    }
    tx.commit().await.map_err(database)
}
