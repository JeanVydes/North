#![doc = "Verify atomic result settlement through the public Store boundary."]
use north_runtime::{
    Admission, Change, Cursor, EncodedResult, ExecutionId, Fingerprint, Observation, Outcome,
    Owner, PrincipalId, RequestKey, ResultContract, ResultTtl, RetainedResultStore, RetainedStatus,
    RetentionPolicy, Revision, ScopeId, SessionId, State, Store, StoreError, Submission, UtcMillis,
};
use north_store_memory::Memory;

type Check = Result<(), Box<dyn std::error::Error>>;

#[tokio::test]
async fn result_commits_with_terminal_state_and_exact_policy_without_replay() -> Check {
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
    let policy = RetentionPolicy::new(
        ResultContract::new("answer", std::num::NonZeroU32::MIN)?,
        ResultTtl::new(60_000)?,
        std::num::NonZeroUsize::MIN.saturating_add(16_383),
    );
    let request = Submission::new(
        Some(session.clone()),
        RequestKey::new("work")?,
        Fingerprint::new("work-v1:answer-v1")?,
        id.clone(),
    )
    .with_retention(policy.clone());
    assert_eq!(
        store.admit(&owner, &request).await?,
        Admission::Fresh(id.clone())
    );
    let result = EncodedResult::new(
        policy.contract().clone(),
        std::num::NonZeroUsize::MIN.saturating_add(16_383),
        Box::new(42_u16.to_be_bytes()),
    )?;
    let read = || store.read_retained(&owner, Some(&session), &id);
    let active = assert_rejected_without_settlement(&store, &owner, &session, &id, &result).await?;
    let before = UtcMillis::try_from(std::time::SystemTime::now())?;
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
    let RetainedStatus::Ready(retained) = read().await? else {
        return Err("missing committed data".into());
    };
    assert_eq!(retained.bytes(), result.bytes());
    assert!(retained.expires_at() >= policy.ttl().expires_at(before)?);
    assert!(
        retained.expires_at()
            <= policy
                .ttl()
                .expires_at(UtcMillis::try_from(std::time::SystemTime::now())?)?
    );
    let changed = request.clone().with_retention(RetentionPolicy::new(
        policy.contract().clone(),
        ResultTtl::new(30_000)?,
        std::num::NonZeroUsize::MIN.saturating_add(16_383),
    ));
    assert!(matches!(
        store.admit(&owner, &changed).await,
        Err(StoreError::Conflict)
    ));
    assert_eq!(
        store.admit(&owner, &request).await?,
        Admission::Replay(id.clone())
    );
    assert!(store.close(&owner, &session).await.is_ok());
    assert!(matches!(read().await, Err(StoreError::Missing)));
    Ok(())
}

async fn assert_rejected_without_settlement(
    store: &Memory,
    owner: &Owner,
    session: &SessionId,
    id: &ExecutionId,
    result: &EncodedResult,
) -> Result<north_runtime::Snapshot, Box<dyn std::error::Error>> {
    assert!(matches!(
        store
            .change(
                owner,
                id,
                Revision::new(0),
                Change::CompleteWithResult(result.clone())
            )
            .await,
        Err(StoreError::Conflict)
    ));
    let active = store
        .change(owner, id, Revision::new(0), Change::Start)
        .await?;
    assert!(matches!(
        store
            .change(
                owner,
                id,
                Revision::new(0),
                Change::CompleteWithResult(result.clone())
            )
            .await,
        Err(StoreError::Conflict)
    ));
    assert_eq!(store.snapshot(owner, id).await?.state(), State::Active);
    assert_eq!(
        store.read_retained(owner, Some(session), id).await?,
        RetainedStatus::Pending
    );
    assert_eq!(store.next(owner, id, Cursor::new(1)).await?, None);
    assert!(
        active
            .advance(Change::CompleteWithResult(result.clone()))
            .is_err()
    );
    assert!(matches!(
        store.read_retained(owner, None, id).await,
        Err(StoreError::Missing)
    ));

    assert!(matches!(
        store
            .change(
                owner,
                id,
                active.revision(),
                Change::Settle(Outcome::Completed)
            )
            .await,
        Err(StoreError::Conflict)
    ));
    let wrong = EncodedResult::new(
        ResultContract::new("wrong-result", std::num::NonZeroU32::MIN)?,
        std::num::NonZeroUsize::MIN.saturating_add(16_383),
        Box::new([0]),
    )?;
    assert!(matches!(
        store
            .change(
                owner,
                id,
                active.revision(),
                Change::CompleteWithResult(wrong)
            )
            .await,
        Err(StoreError::Conflict)
    ));
    Ok(active)
}

#[test]
fn encoded_result_enforces_the_byte_ceiling() -> Check {
    let max = 16 * 1024;
    let contract = ResultContract::new("answer", std::num::NonZeroU32::MIN)?;
    let valid = EncodedResult::new(
        contract.clone(),
        std::num::NonZeroUsize::MIN.saturating_add(16_383),
        vec![0; max].into_boxed_slice(),
    )?;
    assert_eq!(valid.bytes().len(), max);
    let beyond = max.checked_add(1).ok_or("invalid test limit")?;
    assert_eq!(
        EncodedResult::new(
            contract,
            std::num::NonZeroUsize::MIN.saturating_add(16_383),
            vec![0; beyond].into_boxed_slice()
        ),
        Err(north_runtime::InvalidInput::ResultSize)
    );
    assert!(ResultTtl::new(0).is_err());
    assert_eq!(ResultTtl::new(86_400_001)?.get(), 86_400_001);
    assert!(
        ResultTtl::new(1)?
            .expires_at(UtcMillis::from_unix_millis(u64::MAX))
            .is_err()
    );
    Ok(())
}
