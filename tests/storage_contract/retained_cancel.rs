//! The same cancellation and slot-reuse oracle on both production adapter families.
use north_runtime::{
    Admission, Change, Cursor, EncodedResult, ExecutionId, Fingerprint, Observation, Outcome,
    Owner, PrincipalId, RequestKey, ResultContract, ResultTtl, RetainedResultStore, RetainedStatus,
    RetentionPolicy, ScopeId, Snapshot, State, Store, StoreError, Submission,
};
use std::num::{NonZeroU32, NonZeroUsize};

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn work(label: &str, policy: &RetentionPolicy) -> Check<Submission> {
    Ok(Submission::new(
        None,
        RequestKey::new(label)?,
        Fingerprint::new("retention")?,
        ExecutionId::new(label)?,
    )
    .with_retention(policy.clone()))
}

pub(super) async fn verify<S: Store + RetainedResultStore>(store: &S) -> Check {
    let owner = Owner::new(PrincipalId::new("cancel-retained")?, ScopeId::new("quota")?);
    let policy = RetentionPolicy::new(
        ResultContract::new("cancel", NonZeroU32::MIN)?,
        ResultTtl::new(120_000)?,
        NonZeroUsize::new(16_384).ok_or("empty budget")?,
    );
    let body = EncodedResult::new(
        policy.contract().clone(),
        policy.max_encoded_bytes(),
        Box::from(b"answer".as_slice()),
    )?;
    // Hold all but one slot under the current production owner profile.
    for i in 1..64 {
        let held = work(&format!("held-{i}"), &policy)?;
        assert_eq!(
            store.admit(&owner, &held).await?,
            Admission::Fresh(held.execution().clone())
        );
    }
    let early = work("early", &policy)?;
    let running = work("running", &policy)?;
    let completed = work("completed", &policy)?;
    let id = early.execution();
    assert_eq!(
        store.admit(&owner, &early).await?,
        Admission::Fresh(id.clone())
    );
    assert!(matches!(
        store.admit(&owner, &running).await,
        Err(StoreError::ResultCapacity)
    ));
    let done = store.request_cancel(&owner, id).await?;
    assert_eq!(done.state(), State::Terminal(Outcome::Cancelled));
    assert_eq!(
        store.next(&owner, id, Cursor::new(0)).await?,
        Some((done.cursor(), Observation::Terminal(Outcome::Cancelled)))
    );
    assert_eq!(
        store.read_retained(&owner, None, id).await?,
        RetainedStatus::Absent
    );
    assert_eq!(
        store.admit(&owner, &early).await?,
        Admission::Replay(id.clone())
    );
    cancel_active(store, &owner, &running, &completed, &body).await?;
    settled_first(store, &owner, &completed, body).await
}

async fn start(store: &impl Store, owner: &Owner, request: &Submission) -> Check<Snapshot> {
    let id = request.execution();
    assert_eq!(
        store.admit(owner, request).await?,
        Admission::Fresh(id.clone())
    );
    Ok(store
        .change(owner, id, Snapshot::admitted().revision(), Change::Start)
        .await?)
}

async fn cancel_active<S: Store + RetainedResultStore>(
    store: &S,
    owner: &Owner,
    request: &Submission,
    next: &Submission,
    body: &EncodedResult,
) -> Check {
    let id = request.execution();
    let started = start(store, owner, request).await?;
    let pending = store.request_cancel(owner, id).await?;
    assert_eq!(pending.state(), State::Cancelling);
    assert_eq!(pending.cursor(), started.cursor());
    for revision in [started.revision(), pending.revision()] {
        assert!(matches!(
            store
                .change(
                    owner,
                    id,
                    revision,
                    Change::CompleteWithResult(body.clone())
                )
                .await,
            Err(StoreError::Conflict)
        ));
    }
    assert_eq!(
        store.read_retained(owner, None, id).await?,
        RetainedStatus::Pending
    );
    assert!(matches!(
        store.admit(owner, next).await,
        Err(StoreError::ResultCapacity)
    ));
    let done = store
        .change(
            owner,
            id,
            pending.revision(),
            Change::Settle(Outcome::Cancelled),
        )
        .await?;
    assert_eq!(store.request_cancel(owner, id).await?, done);
    assert_eq!(
        store.read_retained(owner, None, id).await?,
        RetainedStatus::Absent
    );
    assert_eq!(
        store.admit(owner, request).await?,
        Admission::Replay(id.clone())
    );
    Ok(())
}

async fn settled_first<S: Store + RetainedResultStore>(
    store: &S,
    owner: &Owner,
    request: &Submission,
    body: EncodedResult,
) -> Check {
    let id = request.execution();
    let active = start(store, owner, request).await?;
    let done = store
        .change(
            owner,
            id,
            active.revision(),
            Change::CompleteWithResult(body),
        )
        .await?;
    let ready = store.read_retained(owner, None, id).await?;
    assert!(matches!(ready, RetainedStatus::Ready(_)));
    assert_eq!(store.request_cancel(owner, id).await?, done);
    assert_eq!(store.read_retained(owner, None, id).await?, ready);
    assert_eq!(
        store.admit(owner, request).await?,
        Admission::Replay(id.clone())
    );
    Ok(())
}
