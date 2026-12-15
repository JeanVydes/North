use super::Test;
use crate::RelationalStore;
use north_runtime::{
    Change, EncodedResult, ExecutionId, Fingerprint, Observation, Outcome, Owner, PrincipalId,
    RequestKey, ResultContract, RetainedResultStore, RetainedStatus, ScopeId, SessionId, Snapshot,
    Store, StoreError, Submission,
};
use std::num::NonZeroU64;

pub(super) async fn verify(store: &RelationalStore) -> Test {
    let owner = Owner::new(
        PrincipalId::new("result-principal")?,
        ScopeId::new("scope")?,
    );
    let session = SessionId::new("result-session")?;
    let id = ExecutionId::new("retained-execution")?;
    let key = RequestKey::new("result")?;
    let fp = Fingerprint::new("result-fingerprint")?;
    assert_eq!(store.create(&owner, &key, &fp, &session).await?, session);
    let work = Submission::new(Some(session.clone()), key, fp, id.clone());
    let _admitted = store.admit(&owner, &work).await?;
    let active = store
        .change(&owner, &id, Snapshot::admitted().revision(), Change::Start)
        .await?;
    let result = example_result()?;
    complete_distinct_concurrently(store, &owner, &result).await?;
    reject_cancelled_completion(store, &owner, &result).await?;
    let expiry = result.expires_at_unix_millis().get();
    assert_eq!(
        store.read_retained(&owner, Some(&session), &id, 0).await?,
        RetainedStatus::Pending
    );
    let completed = store
        .change(
            &owner,
            &id,
            active.revision(),
            Change::CompleteWithResult(result.clone()),
        )
        .await?;
    assert_eq!(
        store.next(&owner, &id, active.cursor()).await?,
        Some((
            completed.cursor(),
            Observation::Terminal(Outcome::Completed)
        ))
    );
    assert_eq!(
        store.read_retained(&owner, Some(&session), &id, 0).await?,
        RetainedStatus::Ready(result)
    );
    assert_eq!(
        store
            .read_retained(&owner, Some(&session), &id, expiry)
            .await?,
        RetainedStatus::Expired
    );
    let other = Owner::new(PrincipalId::new("other")?, ScopeId::new("scope")?);
    for (actor, group) in [(&owner, None), (&other, Some(&session))] {
        assert!(matches!(
            store.read_retained(actor, group, &id, 0).await,
            Err(StoreError::Missing)
        ));
    }
    store.close(&owner, &session).await?;
    assert!(matches!(
        store.read_retained(&owner, Some(&session), &id, 0).await,
        Err(StoreError::Missing)
    ));
    Ok(())
}

fn example_result() -> Result<EncodedResult, Box<dyn std::error::Error>> {
    let expires = NonZeroU64::MAX;
    Ok(EncodedResult::new(
        ResultContract::new("test/v1")?,
        Box::from(b"result\x00\xff".as_slice()),
        expires,
    )?)
}

async fn reject_cancelled_completion(
    store: &RelationalStore,
    owner: &Owner,
    result: &EncodedResult,
) -> Test {
    let id = ExecutionId::new("cancelled-result-execution")?;
    let work = Submission::new(
        None,
        RequestKey::new("cancelled-result")?,
        Fingerprint::new("cancelled-result")?,
        id.clone(),
    );
    let _ = store.admit(owner, &work).await?;
    let active = store
        .change(owner, &id, Snapshot::admitted().revision(), Change::Start)
        .await?;
    let cancelling = store
        .change(owner, &id, active.revision(), Change::Cancel)
        .await?;
    assert!(matches!(
        store
            .change(
                owner,
                &id,
                cancelling.revision(),
                Change::CompleteWithResult(result.clone())
            )
            .await,
        Err(StoreError::Conflict)
    ));
    assert_eq!(store.snapshot(owner, &id).await?, cancelling);
    assert_eq!(
        store.read_retained(owner, None, &id, 0).await?,
        RetainedStatus::Pending
    );
    let _ = store
        .change(
            owner,
            &id,
            cancelling.revision(),
            Change::Settle(Outcome::Cancelled),
        )
        .await?;
    Ok(())
}

async fn complete_distinct_concurrently(
    store: &RelationalStore,
    owner: &Owner,
    result: &EncodedResult,
) -> Test {
    let first = ExecutionId::new("quota-concurrent-first")?;
    let second = ExecutionId::new("quota-concurrent-second")?;
    for id in [&first, &second] {
        let request = Submission::new(
            None,
            RequestKey::new(id.as_str())?,
            Fingerprint::new("parallel")?,
            id.clone(),
        );
        let _ = store.admit(owner, &request).await?;
        let _ = store
            .change(owner, id, Snapshot::admitted().revision(), Change::Start)
            .await?;
    }
    let submit = |id| {
        store.change(
            owner,
            id,
            north_runtime::Revision::new(1),
            Change::CompleteWithResult(result.clone()),
        )
    };
    let (one, two) = tokio::join!(submit(&first), submit(&second));
    assert_eq!(
        one?.state(),
        north_runtime::State::Terminal(Outcome::Completed)
    );
    assert_eq!(
        two?.state(),
        north_runtime::State::Terminal(Outcome::Completed)
    );
    for id in [&first, &second] {
        assert_eq!(
            store.read_retained(owner, None, id, 0).await?,
            RetainedStatus::Ready(result.clone())
        );
    }
    Ok(())
}
