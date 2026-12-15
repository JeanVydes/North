use super::{Test, database};
use crate::RelationalStore;
use north_runtime::{
    Change, EncodedResult, ExecutionId, Fingerprint, Owner, PrincipalId, RequestKey,
    ResultContract, ResultTtl, RetainedResultStore, RetainedStatus, RetentionPolicy, ScopeId,
    Snapshot, Store, StoreError, Submission, UtcMillis,
};
use sea_orm::{ConnectionTrait, Database};
#[tokio::test]
async fn failed_public_append_rolls_back_body_and_terminal_cas_then_reopen_preserves_both() -> Test
{
    let (directory, db) = database(false).await?;
    let store = RelationalStore { db, epoch: None };
    let owner = Owner::new(PrincipalId::new("rollback")?, ScopeId::new("scope")?);
    let id = ExecutionId::new("rollback-execution")?;
    let active = start(&store, &owner, &id).await?;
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
        store.read_retained(&owner, None, &id).await?,
        RetainedStatus::Pending
    );
    let row = store
        .db
        .query_one_raw(crate::bound(
            sea_orm::DatabaseBackend::Sqlite,
            "SELECT body IS NULL AND expires_at IS NULL AS reserved FROM retained_results",
            [],
        )?)
        .await?
        .ok_or("failed settlement dropped the reservation")?;
    assert!(row.try_get::<bool>("", "reserved")?);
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
    let RetainedStatus::Ready(value) = reopened.read_retained(&owner, None, &id).await? else {
        return Err("committed result did not survive reopen".into());
    };
    assert_eq!(value.contract(), result.contract());
    assert_eq!(value.bytes(), result.bytes());
    Ok(())
}

#[tokio::test]
async fn first_expiry_is_fenced_and_later_reclamation_never_resurrects() -> Test {
    let (_directory, db) = database(false).await?;
    let store = RelationalStore { db, epoch: None };
    let owner = Owner::new(PrincipalId::new("expiry")?, ScopeId::new("scope")?);
    let id = ExecutionId::new("expired-execution")?;
    let active = start(&store, &owner, &id).await?;
    let completed = store
        .change(
            &owner,
            &id,
            active.revision(),
            Change::CompleteWithResult(result()?),
        )
        .await?;
    // Both metadata fields encode epoch 86,400,000 (equal to TTL). Reset the floor to
    // force the first proven expiry path without sleeping or injecting clocks.
    store
        .db
        .execute_unprepared(
            "UPDATE retained_result_quota SET observed_time=NULL;
         UPDATE retained_results SET expires_at=x'0000000005265c00';
         UPDATE executions SET result_expiry=x'0000000005265c00' WHERE result_expiry IS NOT NULL",
        )
        .await?;
    assert_eq!(
        store.read_retained(&owner, None, &id).await?,
        RetainedStatus::Expired
    );
    assert!(actual_floor(&store).await? > 86_400_000_u64.to_be_bytes().to_vec());
    assert_eq!(slots(&store).await?, 1, "read erased a result body");
    // A trusted sample behind an already recorded floor cannot make the
    // terminal result readable again.
    set_floor(&store, u64::MAX).await?;
    assert_eq!(
        store.read_retained(&owner, None, &id).await?,
        RetainedStatus::Expired
    );
    set_floor(&store, 86_400_000).await?;
    let replacement = ExecutionId::new("replacement")?;
    let _ = start(&store, &owner, &replacement).await?;
    assert_eq!(slots(&store).await?, 1);
    assert_eq!(store.snapshot(&owner, &id).await?, completed);
    assert_eq!(
        store.read_retained(&owner, None, &id).await?,
        RetainedStatus::Expired
    );
    Ok(())
}

#[tokio::test]
async fn clock_rollback_and_corruption_are_distinct_fail_closed_reads() -> Test {
    let (_directory, db) = database(false).await?;
    let store = RelationalStore { db, epoch: None };
    let owner = Owner::new(PrincipalId::new("clock")?, ScopeId::new("scope")?);
    let id = ExecutionId::new("clock-execution")?;
    let active = start(&store, &owner, &id).await?;
    let _ = store
        .change(
            &owner,
            &id,
            active.revision(),
            Change::CompleteWithResult(result()?),
        )
        .await?;
    // A new floor in the future, below the 24h expiry, means time cannot
    // authorize disclosure. This differs from a corrupt/missing body.
    let now = UtcMillis::try_from(std::time::SystemTime::now())?.get();
    set_floor(&store, now.checked_add(600_000).ok_or("clock overflow")?).await?;
    assert!(matches!(
        store.read_retained(&owner, None, &id).await,
        Err(StoreError::ClockRollback)
    ));
    set_floor(&store, 0).await?;
    store
        .db
        .execute_unprepared("DELETE FROM retained_results")
        .await?;
    assert!(matches!(
        store.read_retained(&owner, None, &id).await,
        Err(StoreError::Corrupt)
    ));
    Ok(())
}

async fn start(
    store: &RelationalStore,
    owner: &Owner,
    id: &ExecutionId,
) -> Result<Snapshot, Box<dyn std::error::Error>> {
    let work = Submission::new(
        None,
        RequestKey::new(id.as_str())?,
        Fingerprint::new(id.as_str())?,
        id.clone(),
    )
    .with_retention(RetentionPolicy::new(
        ResultContract::new("rollback", std::num::NonZeroU32::MIN)?,
        ResultTtl::new(86_400_000)?,
        crate::retained::V5_MAX_BYTES,
    ));
    let _ = store.admit(owner, &work).await?;
    Ok(store
        .change(owner, id, Snapshot::admitted().revision(), Change::Start)
        .await?)
}

fn result() -> Result<EncodedResult, Box<dyn std::error::Error>> {
    Ok(EncodedResult::new(
        ResultContract::new("rollback", std::num::NonZeroU32::MIN)?,
        crate::retained::V5_MAX_BYTES,
        Box::from(b"payload".as_slice()),
    )?)
}

async fn set_floor(store: &RelationalStore, at: u64) -> Test {
    store
        .db
        .execute_raw(crate::bound(
            sea_orm::DatabaseBackend::Sqlite,
            "UPDATE retained_result_quota SET observed_time=?",
            [at.to_be_bytes().to_vec().into()],
        )?)
        .await?;
    Ok(())
}

async fn actual_floor(store: &RelationalStore) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let row = store
        .db
        .query_one_raw(crate::bound(
            sea_orm::DatabaseBackend::Sqlite,
            "SELECT observed_time FROM retained_result_quota",
            [],
        )?)
        .await?
        .ok_or("observed time missing")?;
    Ok(row.try_get("", "observed_time")?)
}

async fn slots(store: &RelationalStore) -> Result<i64, Box<dyn std::error::Error>> {
    let row = store
        .db
        .query_one_raw(crate::bound(
            sea_orm::DatabaseBackend::Sqlite,
            "SELECT COUNT(*) AS n FROM retained_results",
            [],
        )?)
        .await?
        .ok_or("retained count missing")?;
    Ok(row.try_get("", "n")?)
}

#[tokio::test]
async fn receipt_and_result_reject_noncanonical_persisted_encoding() -> Test {
    let (_directory, db) = database(false).await?;
    let store = RelationalStore { db, epoch: None };
    let owner = Owner::new(PrincipalId::new("encoding")?, ScopeId::new("scope")?);
    let id = ExecutionId::new("versioned-result")?;
    let contract = ResultContract::new("rollback", std::num::NonZeroU32::MIN)?;
    let work = Submission::new(
        None,
        RequestKey::new(id.as_str())?,
        Fingerprint::new(id.as_str())?,
        id.clone(),
    )
    .with_retention(RetentionPolicy::new(
        contract,
        ResultTtl::new(86_400_000)?,
        crate::retained::V5_MAX_BYTES,
    ));
    let _ = store.admit(&owner, &work).await?;
    let active = store
        .change(&owner, &id, Snapshot::admitted().revision(), Change::Start)
        .await?;
    let _ = store
        .change(
            &owner,
            &id,
            active.revision(),
            Change::CompleteWithResult(result()?),
        )
        .await?;
    // Inspect exact bytes before corrupting the fixture metadata.
    let row = store
        .db
        .query_one_raw(crate::bound(
            sea_orm::DatabaseBackend::Sqlite,
            "SELECT result_contract FROM executions",
            [],
        )?)
        .await?
        .ok_or("result encoding missing")?;
    assert_eq!(
        row.try_get::<Vec<u8>>("", "result_contract")?,
        b"rollback:1"
    );
    for malformed in [
        b"rollback:01".as_slice(),
        b"rollback:0",
        b"rollback:+1",
        b"rollback",
        b"rollback:4294967296",
        b"rollback:1:1",
        b"\xff:1",
    ] {
        store
            .db
            .execute_raw(crate::bound(
                sea_orm::DatabaseBackend::Sqlite,
                "UPDATE executions SET result_contract=?",
                [malformed.to_vec().into()],
            )?)
            .await?;
        assert!(matches!(
            store.receipt(&owner, &work).await,
            Err(StoreError::Corrupt)
        ));
        assert!(matches!(
            store.read_retained(&owner, None, &id).await,
            Err(StoreError::Corrupt)
        ));
        assert!(matches!(
            store.admit(&owner, &work).await,
            Err(StoreError::Corrupt)
        ));
    }
    Ok(())
}
