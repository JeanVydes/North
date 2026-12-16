use super::Test;
use crate::RelationalStore;
use north_runtime::{
    Change, EncodedResult, ExecutionId, Fingerprint, Observation, Outcome, Owner, PrincipalId,
    RequestKey, ResultContract, ResultTtl, RetainedResultStore, RetainedStatus, RetentionPolicy,
    ScopeId, SessionId, Snapshot, State, Store, StoreError, Submission,
};

mod quota;

const ENCODING: &str = "test";

pub(super) async fn verify(store: &RelationalStore) -> Test {
    quota::verify(store).await?;
    let owner = actor("result-principal", "scope")?;
    let session = SessionId::new("result-session")?;
    let id = ExecutionId::new("retained-execution")?;
    let key = RequestKey::new("result")?;
    let fp = Fingerprint::new("result-fingerprint")?;
    assert_eq!(store.create(&owner, &key, &fp, &session).await?, session);
    let policy = policy()?;
    let work =
        Submission::new(Some(session.clone()), key, fp, id.clone()).with_retention(policy.clone());
    let active = start(store, &owner, &work).await?;
    let body = body(&policy)?;
    assert_eq!(
        store.read_retained(&owner, Some(&session), &id).await?,
        RetainedStatus::Pending
    );
    assert!(matches!(
        store
            .change(
                &owner,
                &id,
                active.revision(),
                Change::Settle(Outcome::Completed)
            )
            .await,
        Err(StoreError::Conflict)
    ));
    let completed = store
        .change(
            &owner,
            &id,
            active.revision(),
            Change::CompleteWithResult(body.clone()),
        )
        .await?;
    assert_eq!(
        store.next(&owner, &id, active.cursor()).await?,
        Some((
            completed.cursor(),
            Observation::Terminal(Outcome::Completed)
        ))
    );
    assert_body(store, &owner, Some(&session), &id, &body).await?;
    let other = actor("other", "scope")?;
    for (actor, group) in [(&owner, None), (&other, Some(&session))] {
        assert!(matches!(
            store.read_retained(actor, group, &id).await,
            Err(StoreError::Missing)
        ));
    }
    store.close(&owner, &session).await?;
    assert!(matches!(
        store.read_retained(&owner, Some(&session), &id).await,
        Err(StoreError::Missing)
    ));
    concurrent_completions(store, &owner, &policy, &body).await?;
    cancel_releases_pending(store, &owner, &policy, &body).await
}

fn actor(principal: &str, scope: &str) -> Result<Owner, Box<dyn std::error::Error>> {
    Ok(Owner::new(
        PrincipalId::new(principal)?,
        ScopeId::new(scope)?,
    ))
}

fn policy() -> Result<RetentionPolicy, Box<dyn std::error::Error>> {
    Ok(RetentionPolicy::new(
        ResultContract::new(ENCODING, std::num::NonZeroU32::MIN)?,
        ResultTtl::new(120_000)?,
        crate::retained::V5_MAX_BYTES,
    ))
}

fn body(policy: &RetentionPolicy) -> Result<EncodedResult, Box<dyn std::error::Error>> {
    Ok(EncodedResult::new(
        policy.contract().clone(),
        crate::retained::V5_MAX_BYTES,
        Box::from(b"result\x00\xff".as_slice()),
    )?)
}

fn proposal(
    label: &str,
    policy: &RetentionPolicy,
) -> Result<Submission, Box<dyn std::error::Error>> {
    Ok(Submission::new(
        None,
        RequestKey::new(label)?,
        Fingerprint::new("retained")?,
        ExecutionId::new(label)?,
    )
    .with_retention(policy.clone()))
}

async fn start(
    store: &RelationalStore,
    owner: &Owner,
    work: &Submission,
) -> Result<Snapshot, Box<dyn std::error::Error>> {
    let _ = store.admit(owner, work).await?;
    Ok(store
        .change(
            owner,
            work.execution(),
            Snapshot::admitted().revision(),
            Change::Start,
        )
        .await?)
}

async fn assert_body(
    store: &RelationalStore,
    owner: &Owner,
    session: Option<&SessionId>,
    id: &ExecutionId,
    expected: &EncodedResult,
) -> Test {
    let RetainedStatus::Ready(value) = store.read_retained(owner, session, id).await? else {
        return Err("committed result is not readable".into());
    };
    assert_eq!(value.contract(), expected.contract());
    assert_eq!(value.bytes(), expected.bytes());
    Ok(())
}

async fn cancel_releases_pending(
    store: &RelationalStore,
    owner: &Owner,
    policy: &RetentionPolicy,
    body: &EncodedResult,
) -> Test {
    let work = proposal("cancelled-result", policy)?;
    let id = work.execution();
    let active = start(store, owner, &work).await?;
    let cancelling = store
        .change(owner, id, active.revision(), Change::Cancel)
        .await?;
    assert!(matches!(
        store
            .change(
                owner,
                id,
                cancelling.revision(),
                Change::CompleteWithResult(body.clone())
            )
            .await,
        Err(StoreError::Conflict)
    ));
    assert_eq!(store.snapshot(owner, id).await?, cancelling);
    assert_eq!(
        store.read_retained(owner, None, id).await?,
        RetainedStatus::Pending
    );
    let _ = store
        .change(
            owner,
            id,
            cancelling.revision(),
            Change::Settle(Outcome::Cancelled),
        )
        .await?;
    assert_eq!(
        store.read_retained(owner, None, id).await?,
        RetainedStatus::Absent
    );
    Ok(())
}

async fn concurrent_completions(
    store: &RelationalStore,
    owner: &Owner,
    policy: &RetentionPolicy,
    body: &EncodedResult,
) -> Test {
    let a = proposal("parallel-first", policy)?;
    let b = proposal("parallel-second", policy)?;
    let first = start(store, owner, &a).await?;
    let second = start(store, owner, &b).await?;
    let (one, two) = tokio::join!(
        store.change(
            owner,
            a.execution(),
            first.revision(),
            Change::CompleteWithResult(body.clone())
        ),
        store.change(
            owner,
            b.execution(),
            second.revision(),
            Change::CompleteWithResult(body.clone())
        ),
    );
    assert_eq!(one?.state(), State::Terminal(Outcome::Completed));
    assert_eq!(two?.state(), State::Terminal(Outcome::Completed));
    for work in [&a, &b] {
        assert_body(store, owner, None, work.execution(), body).await?;
    }
    Ok(())
}
