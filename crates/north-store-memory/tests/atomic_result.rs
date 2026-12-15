#![doc = "Verify atomic result settlement through the public Store boundary."]
use north_runtime::{
    Admission, Change, Cursor, EncodedResult, ExecutionId, Fingerprint, Observation, Outcome,
    Owner, PrincipalId, RequestKey, ResultContract, RetainedResultStore, RetainedStatus, Revision,
    ScopeId, SessionId, State, Store, StoreError, Submission,
};
use north_store_memory::Memory;
use std::num::NonZeroU64;

type Check = Result<(), Box<dyn std::error::Error>>;

#[tokio::test]
async fn result_commits_with_terminal_state_and_expires_without_replay() -> Check {
    let store = Memory::new();
    let owner = Owner::new(PrincipalId::new("actor")?, ScopeId::new("scope")?);
    let session = SessionId::new("session")?;
    store
        .create(
            &owner,
            &RequestKey::new("create")?,
            &Fingerprint::new("session-v1")?,
            &session,
        )
        .await?;
    let id = ExecutionId::new("work")?;
    let request = Submission::new(
        Some(session.clone()),
        RequestKey::new("work")?,
        Fingerprint::new("work-v1:answer-v1")?,
        id.clone(),
    );
    assert_eq!(
        store.admit(&owner, &request).await?,
        Admission::Fresh(id.clone())
    );
    let result = EncodedResult::new(
        ResultContract::new("answer-v1")?,
        Box::new(42_u16.to_be_bytes()),
        NonZeroU64::new(10).ok_or("bad time")?,
    )?;
    let read = |at| store.read_retained(&owner, Some(&session), &id, at);
    assert!(matches!(
        store
            .change(
                &owner,
                &id,
                Revision::new(0),
                Change::CompleteWithResult(result.clone())
            )
            .await,
        Err(StoreError::Conflict)
    ));
    let active = store
        .change(&owner, &id, Revision::new(0), Change::Start)
        .await?;
    assert!(matches!(
        store
            .change(
                &owner,
                &id,
                Revision::new(0),
                Change::CompleteWithResult(result.clone())
            )
            .await,
        Err(StoreError::Conflict)
    ));
    assert_eq!(store.snapshot(&owner, &id).await?.state(), State::Active);
    assert_eq!(read(9).await?, RetainedStatus::Pending);
    assert_eq!(store.next(&owner, &id, Cursor::new(1)).await?, None);
    assert!(
        active
            .advance(Change::CompleteWithResult(result.clone()))
            .is_err()
    );
    assert!(matches!(
        store.read_retained(&owner, None, &id, 9).await,
        Err(StoreError::Missing)
    ));

    let settled = store
        .change(
            &owner,
            &id,
            active.revision(),
            Change::CompleteWithResult(result.clone()),
        )
        .await?;
    assert_eq!(settled.state(), State::Terminal(Outcome::Completed));
    assert_eq!(
        store.next(&owner, &id, Cursor::new(1)).await?,
        Some((settled.cursor(), Observation::Terminal(Outcome::Completed)))
    );
    assert_eq!(read(9).await?, RetainedStatus::Ready(result));
    assert_eq!(read(10).await?, RetainedStatus::Expired);
    assert_eq!(
        store.admit(&owner, &request).await?,
        Admission::Replay(id.clone())
    );
    assert!(store.close(&owner, &session).await.is_ok());
    assert!(matches!(read(10).await, Err(StoreError::Missing)));
    Ok(())
}

#[test]
fn encoded_result_enforces_the_byte_ceiling() -> Check {
    let max = north_runtime::MAX_RESULT_BYTES;
    let contract = ResultContract::new("answer-v1")?;
    let expires_at = NonZeroU64::MIN;
    let valid = EncodedResult::new(
        contract.clone(),
        vec![0; max].into_boxed_slice(),
        expires_at,
    )?;
    assert_eq!(valid.bytes().len(), max);
    let beyond = max.checked_add(1).ok_or("invalid test limit")?;
    assert_eq!(
        EncodedResult::new(contract, vec![0; beyond].into_boxed_slice(), expires_at),
        Err(north_runtime::InvalidInput::ResultSize)
    );
    Ok(())
}
