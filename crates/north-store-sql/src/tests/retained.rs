use super::{Test, database};
use crate::RelationalStore;
use north_runtime::{
    Change, EncodedResult, ExecutionId, Fingerprint, Owner, PrincipalId, RequestKey,
    ResultContract, RetainedResultStore, RetainedStatus, ScopeId, Snapshot, Store, Submission,
};
use sea_orm::{ConnectionTrait, Database};
use std::{num::NonZeroU64, time::SystemTime};

#[tokio::test]
async fn failed_public_append_rolls_back_body_and_terminal_cas_then_reopen_preserves_both() -> Test
{
    let (directory, db) = database(false).await?;
    let store = RelationalStore { db, epoch: None };
    let owner = Owner::new(PrincipalId::new("rollback")?, ScopeId::new("scope")?);
    let id = ExecutionId::new("rollback-execution")?;
    let work = Submission::new(
        None,
        RequestKey::new("rollback")?,
        Fingerprint::new("rollback")?,
        id.clone(),
    );
    let _ = store.admit(&owner, &work).await?;
    let active = store
        .change(&owner, &id, Snapshot::admitted().revision(), Change::Start)
        .await?;
    let result = result()?;
    store
        .db
        .execute_unprepared(
            "CREATE TRIGGER refuse_result_terminal BEFORE INSERT ON observations
         WHEN NEW.kind='completed' BEGIN SELECT RAISE(ABORT, 'injected append failure'); END",
        )
        .await?;
    assert!(
        store
            .change(
                &owner,
                &id,
                active.revision(),
                Change::CompleteWithResult(result.clone())
            )
            .await
            .is_err()
    );
    assert_eq!(store.snapshot(&owner, &id).await?, active);
    assert_eq!(store.next(&owner, &id, active.cursor()).await?, None);
    assert_eq!(
        store.read_retained(&owner, None, &id, 0).await?,
        RetainedStatus::Pending
    );
    assert!(
        store
            .db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Sqlite,
                "SELECT 1 FROM retained_results LIMIT 1"
            ))
            .await?
            .is_none()
    );
    store
        .db
        .execute_unprepared("DROP TRIGGER refuse_result_terminal")
        .await?;
    let completed = store
        .change(
            &owner,
            &id,
            active.revision(),
            Change::CompleteWithResult(result.clone()),
        )
        .await?;
    store.db.close().await?;

    let path = directory.path().join("test.sqlite");
    let db = Database::connect(format!("sqlite://{}?mode=rw", path.display())).await?;
    let reopened = RelationalStore { db, epoch: None };
    assert_eq!(reopened.snapshot(&owner, &id).await?, completed);
    assert_eq!(
        reopened.read_retained(&owner, None, &id, 0).await?,
        RetainedStatus::Ready(result.clone())
    );
    expire_and_reclaim(&reopened, &owner, &id, result).await
}

fn result() -> Result<EncodedResult, Box<dyn std::error::Error>> {
    let now = u64::try_from(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_millis(),
    )?;
    let expiry = now
        .checked_add(120_000)
        .and_then(NonZeroU64::new)
        .ok_or("invalid expiry")?;
    Ok(EncodedResult::new(
        ResultContract::new("rollback/v1")?,
        Box::from(b"payload".as_slice()),
        expiry,
    )?)
}

async fn expire_and_reclaim(
    store: &RelationalStore,
    owner: &Owner,
    id: &ExecutionId,
    newer: EncodedResult,
) -> Test {
    // Advance only fixture storage metadata, avoiding a sleep or a
    // production expiry-clock override. Both fields encode epoch 1.
    store
        .db
        .execute_unprepared(
            "UPDATE retained_results SET expires_at=x'0000000000000001';
         UPDATE executions SET result_expiry=x'0000000000000001' WHERE result_expiry IS NOT NULL",
        )
        .await?;
    assert_eq!(
        store.read_retained(owner, None, id, 1).await?,
        RetainedStatus::Expired
    );
    let later = ExecutionId::new("replacement")?;
    let work = Submission::new(
        None,
        RequestKey::new("replacement")?,
        Fingerprint::new("replacement")?,
        later.clone(),
    );
    let _ = store.admit(owner, &work).await?;
    let active = store
        .change(
            owner,
            &later,
            Snapshot::admitted().revision(),
            Change::Start,
        )
        .await?;
    let _ = store
        .change(
            owner,
            &later,
            active.revision(),
            Change::CompleteWithResult(newer),
        )
        .await?;
    let row = store
        .db
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Sqlite,
            "SELECT COUNT(*) AS n FROM retained_results",
        ))
        .await?
        .ok_or("retained count missing")?;
    assert_eq!(row.try_get::<i64>("", "n")?, 1);
    assert_eq!(
        store.read_retained(owner, None, id, 1).await?,
        RetainedStatus::Expired
    );
    Ok(())
}

#[tokio::test]
async fn result_quota_refusal_definitively_rolls_back_before_terminal_fallback() -> Test {
    let (_directory, db) = database(false).await?;
    let store = RelationalStore { db, epoch: None };
    let owner = Owner::new(PrincipalId::new("quota")?, ScopeId::new("scope")?);
    let body = EncodedResult::new(
        ResultContract::new("quota/v1")?,
        Box::from(b"retained".as_slice()),
        NonZeroU64::MAX,
    )?;
    for n in 1..=128 {
        let id = ExecutionId::new(format!("filled-{n}"))?;
        let active = start_result(&store, &owner, &id).await?;
        store
            .change(
                &owner,
                &id,
                active.revision(),
                Change::CompleteWithResult(body.clone()),
            )
            .await?;
    }
    let id = ExecutionId::new("overflow")?;
    let active = start_result(&store, &owner, &id).await?;
    assert!(matches!(
        store
            .change(
                &owner,
                &id,
                active.revision(),
                Change::CompleteWithResult(body.clone())
            )
            .await,
        Err(north_runtime::StoreError::ResultCapacity)
    ));
    assert_eq!(store.snapshot(&owner, &id).await?, active);
    assert_eq!(store.next(&owner, &id, active.cursor()).await?, None);
    let terminal = store
        .change(
            &owner,
            &id,
            active.revision(),
            Change::Settle(north_runtime::Outcome::Indeterminate),
        )
        .await?;
    assert_eq!(
        store.next(&owner, &id, active.cursor()).await?,
        Some((
            terminal.cursor(),
            north_runtime::Observation::Terminal(north_runtime::Outcome::Indeterminate)
        ))
    );
    assert_eq!(
        store.read_retained(&owner, None, &id, 0).await?,
        RetainedStatus::Absent
    );
    let first = ExecutionId::new("filled-1")?;
    assert_eq!(
        store.read_retained(&owner, None, &first, 0).await?,
        RetainedStatus::Ready(body)
    );
    Ok(())
}

async fn start_result(
    store: &RelationalStore,
    owner: &Owner,
    id: &ExecutionId,
) -> Result<Snapshot, Box<dyn std::error::Error>> {
    let work = Submission::new(
        None,
        RequestKey::new(id.as_str())?,
        Fingerprint::new("quota")?,
        id.clone(),
    );
    let _ = store.admit(owner, &work).await?;
    Ok(store
        .change(owner, id, Snapshot::admitted().revision(), Change::Start)
        .await?)
}
