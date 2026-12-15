//! Test commit fencing through real remote connections and pooled Store calls.

use north_runtime::{
    ExecutionId, Fingerprint, Owner, PrincipalId, RequestKey, ResultContract, ResultTtl,
    RetentionPolicy, ScopeId, Store, StoreError, Submission,
};
use sea_orm::DatabaseConnection;
use std::{error::Error as StdError, num::NonZeroUsize, time::Duration};

use crate::{Error, RelationalStore, mutation, owner};

mod crash;
pub(super) use crash::verify_crash;

pub(super) async fn verify(db: &DatabaseConnection) -> Result<RelationalStore, Box<dyn StdError>> {
    tokio::time::timeout(Duration::from_secs(15), sequence(db)).await?
}

async fn sequence(db: &DatabaseConnection) -> Result<RelationalStore, Box<dyn StdError>> {
    assert!(matches!(
        mutation(db, None).await,
        Err(StoreError::Backend(Error::Ownership))
    ));
    let first = owner::claim(db).await?;
    assert!(matches!(
        owner::claim(db).await,
        Err(StoreError::Backend(Error::Ownership))
    ));
    let writing = mutation(db, Some(&first)).await?;
    // Distinct pool connections must not update the guard while this
    // transaction owns a shared guard lock. The contenders use NOWAIT.
    let (release, claim) = tokio::join!(owner::release(db, &first), owner::claim(db));
    assert!(matches!(
        release,
        Err(StoreError::Backend(Error::Operation))
    ));
    assert!(matches!(claim, Err(StoreError::Backend(Error::Operation))));
    writing.commit().await.map_err(crate::database)?;

    owner::release(db, &first).await?;
    let second = owner::claim(db).await?;
    assert!(matches!(
        owner::release(db, &first).await,
        Err(StoreError::Backend(Error::Ownership))
    ));
    assert_ne!(first, second);
    let stale = RelationalStore {
        db: db.clone(),
        epoch: Some(first),
    };
    let fresh = RelationalStore {
        db: db.clone(),
        epoch: Some(second),
    };
    let owner = Owner::new(PrincipalId::new("remote-epoch")?, ScopeId::new("fixture")?);
    let request = Submission::new(
        None,
        RequestKey::new("epoch")?,
        Fingerprint::new("before")?,
        ExecutionId::new("epoch-test")?,
    );
    assert!(matches!(
        stale.admit(&owner, &request).await,
        Err(StoreError::Backend(Error::Ownership))
    ));
    assert!(matches!(
        stale.pending(&owner, NonZeroUsize::MIN).await,
        Err(StoreError::Backend(Error::Ownership))
    ));
    assert_eq!(fresh.receipt(&owner, &request).await?, None);
    assert!(matches!(
        fresh.admit(&owner, &request).await?,
        north_runtime::Admission::Fresh(_)
    ));
    assert!(matches!(
        stale.request_cancel(&owner, request.execution()).await,
        Err(StoreError::Backend(Error::Ownership))
    ));
    assert_eq!(
        fresh.snapshot(&owner, request.execution()).await?,
        north_runtime::Snapshot::admitted()
    );
    let closed = fresh.request_cancel(&owner, request.execution()).await?;
    assert!(matches!(
        stale.request_cancel(&owner, request.execution()).await,
        Err(StoreError::Backend(Error::Ownership))
    ));
    assert_eq!(fresh.snapshot(&owner, request.execution()).await?, closed);
    verify_retained_fence(&stale, &fresh, &owner).await?;
    Ok(fresh)
}

async fn verify_retained_fence(
    stale: &RelationalStore,
    fresh: &RelationalStore,
    owner: &Owner,
) -> Result<(), Box<dyn StdError>> {
    use north_runtime::{Change, EncodedResult, RetainedResultStore, RetainedStatus, Snapshot};
    let contract = ResultContract::new("remote-fence", std::num::NonZeroU32::MIN)?;
    let policy = RetentionPolicy::new(
        contract.clone(),
        ResultTtl::new(60_000)?,
        crate::retained::V5_MAX_BYTES,
    );
    let request = Submission::new(
        None,
        RequestKey::new("retained-epoch")?,
        Fingerprint::new("retained-fence")?,
        ExecutionId::new("retained-epoch-test")?,
    )
    .with_retention(policy);
    assert!(matches!(
        stale.admit(owner, &request).await,
        Err(StoreError::Backend(Error::Ownership))
    ));
    assert_eq!(fresh.receipt(owner, &request).await?, None);
    let _ = fresh.admit(owner, &request).await?;
    let id = request.execution();
    let started = fresh
        .change(owner, id, Snapshot::admitted().revision(), Change::Start)
        .await?;
    let body = EncodedResult::new(
        contract,
        crate::retained::V5_MAX_BYTES,
        Box::from(b"fenced".as_slice()),
    )?;
    assert!(matches!(
        stale
            .change(
                owner,
                id,
                started.revision(),
                Change::CompleteWithResult(body)
            )
            .await,
        Err(StoreError::Backend(Error::Ownership))
    ));
    assert_eq!(
        fresh.read_retained(owner, None, id).await?,
        RetainedStatus::Pending
    );
    let _ = fresh
        .change(owner, id, started.revision(), Change::Recover)
        .await?;
    assert_eq!(
        fresh.read_retained(owner, None, id).await?,
        RetainedStatus::Absent
    );
    Ok(())
}
