use north_runtime::{Admission, ExecutionId, Owner, StoreError, Submission};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction};

use crate::session::{SessionCheck, session_open};
use crate::{ResultOf, bound, consistent_read, database, identity, mutation, owner_keys, unique};

async fn lookup(
    tx: &DatabaseTransaction,
    owner: &Owner,
    request: &Submission,
    check: SessionCheck,
) -> ResultOf<Option<ExecutionId>> {
    if let Some(session) = request.session()
        && session_open(tx, owner, session, check).await? != Some(true)
    {
        return Err(StoreError::Missing);
    }
    let query = bound(
        tx.get_database_backend(),
        "SELECT CASE WHEN octet_length(execution) BETWEEN 1 AND 256 THEN execution END AS execution,CASE WHEN octet_length(fingerprint) BETWEEN 1 AND 256 THEN fingerprint END AS fingerprint,result_contract,result_ttl FROM executions WHERE principal=? AND scope=? AND receipt_scope=? AND request=?",
        owner_keys(owner)
            .into_iter()
            .chain([receipt_scope(request), identity(request.key().as_str())]),
    )?;
    let Some(row) = tx.query_one_raw(query).await.map_err(database)? else {
        return Ok(None);
    };
    let actual: Vec<u8> = row
        .try_get("", "fingerprint")
        .map_err(|_| StoreError::Corrupt)?;
    if actual != request.fingerprint().as_str().as_bytes()
        || crate::retained::policy(&row)?.as_ref() != request.retention()
    {
        return Err(StoreError::Conflict);
    }
    let bytes: Vec<u8> = row
        .try_get("", "execution")
        .map_err(|_| StoreError::Corrupt)?;
    let raw = String::from_utf8(bytes).map_err(|_| StoreError::Corrupt)?;
    let id = ExecutionId::new(raw).map_err(|_| StoreError::Corrupt)?;
    let snapshot = crate::records::load(tx, owner, &id).await?;
    crate::observe::validate_tail(tx, owner, &id, &snapshot).await?;
    Ok(Some(id))
}

// Domain IDs are nonempty byte strings; only an unscoped receipt encodes an
// empty key. The separate nullable session column carries the foreign key.
fn receipt_scope(request: &Submission) -> sea_orm::Value {
    identity(request.session().map_or("", |session| session.as_str()))
}

pub(super) async fn receipt(
    db: &DatabaseConnection,
    owner: &Owner,
    request: &Submission,
) -> ResultOf<Option<ExecutionId>> {
    let tx = consistent_read(db).await?;
    let result = lookup(&tx, owner, request, SessionCheck::Read).await?;
    tx.commit().await.map_err(database)?;
    Ok(result)
}

pub(super) async fn admit(
    db: &DatabaseConnection,
    epoch: Option<&crate::owner::WriteEpoch>,
    owner: &Owner,
    request: &Submission,
) -> ResultOf<Admission> {
    let tx = mutation(db, epoch).await?;
    if let Some(id) = lookup(&tx, owner, request, SessionCheck::Lock).await? {
        tx.commit().await.map_err(database)?;
        return Ok(Admission::Replay(id));
    }
    let session = request
        .session()
        .map(|session| session.as_str().as_bytes().to_vec());
    let policy = request.retention();
    if let Some(policy) = policy {
        crate::retained::validate_fresh(policy)?;
    }
    let contract = policy.map(|policy| policy.contract().as_str().as_bytes().to_vec());
    let ttl = policy
        .map(|policy| crate::records::counter(policy.ttl().get()))
        .transpose()?;
    let insert = bound(
        tx.get_database_backend(),
        "INSERT INTO executions (principal,scope,execution,session,receipt_scope,request,fingerprint,revision,observation_cursor,state,usage_payload,result_contract,result_ttl) VALUES (?,?,?,?,?,?,?,0,0,'admitted',NULL,?,?)",
        owner_keys(owner).into_iter().chain([
            identity(request.execution().as_str()),
            session.into(),
            receipt_scope(request),
            identity(request.key().as_str()),
            identity(request.fingerprint().as_str()),
            contract.into(),
            ttl.into(),
        ]),
    )?;
    match tx.execute_raw(insert).await {
        Ok(row) if row.rows_affected() == 1 => {
            if let Some(policy) = policy {
                let reserved =
                    crate::retained::reserve(&tx, owner, request.execution(), policy).await;
                if let Err(error) = reserved {
                    tx.rollback().await.map_err(database)?;
                    return Err(error);
                }
            }
            tx.commit().await.map_err(database)?;
            Ok(Admission::Fresh(request.execution().clone()))
        }
        Ok(_) => Err(StoreError::Corrupt),
        Err(error) if unique(&error) => {
            tx.rollback().await.map_err(database)?;
            receipt(db, owner, request)
                .await?
                .map(Admission::Replay)
                .ok_or(StoreError::Conflict)
        }
        Err(error) => Err(database(error)),
    }
}
