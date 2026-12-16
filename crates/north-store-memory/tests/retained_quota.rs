#![doc = "Exercise the retained quota at the public admission boundary."]
use north_runtime::{
    Admission, Change, EncodedResult, ExecutionId, Fingerprint, Owner, PrincipalId, RequestKey,
    ResultContract, ResultTtl, RetainedResultStore, RetainedStatus, RetentionPolicy, Revision,
    ScopeId, SessionId, Store, StoreError, Submission,
    supervisor::{SupervisionError, Supervisor, admit_behavior},
};
use north_store_memory::Memory;
use std::{
    convert::Infallible,
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn owner() -> Check<Owner> {
    Ok(Owner::new(
        PrincipalId::new("actor")?,
        ScopeId::new("scope")?,
    ))
}

fn intent(id: &str, session: Option<SessionId>) -> Check<Submission> {
    Ok(Submission::new(
        session,
        RequestKey::new(id)?,
        Fingerprint::new("result:v1")?,
        ExecutionId::new(id)?,
    )
    .with_retention(RetentionPolicy::new(
        ResultContract::new("result", std::num::NonZeroU32::MIN)?,
        ResultTtl::new(60_000)?,
        std::num::NonZeroUsize::MIN.saturating_add(16_383),
    )))
}

async fn open(store: &Memory, owner: &Owner, name: &str) -> Check<SessionId> {
    let id = SessionId::new(name)?;
    Ok(store
        .create(
            owner,
            &RequestKey::new(name)?,
            &Fingerprint::new("session:v1")?,
            &id,
        )
        .await?)
}

async fn seed_completed(store: &Memory, owner: &Owner, session: &SessionId) -> Check {
    for index in 1..MAX_OWNER_RESULT_SLOTS {
        let request = intent(&format!("existing-{index}"), Some(session.clone()))?;
        let id = request.execution();
        assert_eq!(
            store.admit(owner, &request).await?,
            Admission::Fresh(id.clone())
        );
        let start = store
            .change(owner, id, Revision::new(0), Change::Start)
            .await?;
        let value = EncodedResult::new(
            ResultContract::new("result", std::num::NonZeroU32::MIN)?,
            std::num::NonZeroUsize::MIN.saturating_add(16_383),
            Box::new([0]),
        )?;
        store
            .change(
                owner,
                id,
                start.revision(),
                Change::CompleteWithResult(value),
            )
            .await?;
    }
    Ok(())
}

const MAX_OWNER_RESULT_SLOTS: usize = 64;

#[tokio::test]
async fn concurrent_admission_of_last_owner_slot_binds_once_across_sessions() -> Check {
    tokio::time::timeout(Duration::from_secs(5), last_slot()).await?
}

async fn last_slot() -> Check {
    let store = Memory::new();
    let owner = owner()?;
    let archive = open(&store, &owner, "archive").await?;
    seed_completed(&store, &owner, &archive).await?;
    store.close(&owner, &archive).await?;
    let left = open(&store, &owner, "left").await?;
    let right = open(&store, &owner, "right").await?;
    let stop = CancellationToken::new();
    let capacity = NonZeroUsize::new(2).ok_or("invalid test capacity")?;
    let (runtime, worker) =
        Supervisor::start(store, &owner, capacity, capacity, stop.clone()).await?;
    let binds = Arc::new(AtomicUsize::new(0));
    let effects = Arc::new(AtomicUsize::new(0));
    let invoke = |request| {
        let binds = binds.clone();
        let effects = effects.clone();
        admit_behavior(&runtime, &owner, request, move |_, _, scope| {
            let sender = scope.retain_result()?;
            binds.fetch_add(1, Ordering::SeqCst);
            Ok::<_, SupervisionError<Infallible>>(async move {
                effects.fetch_add(1, Ordering::SeqCst);
                sender.stage(Box::new([1])).ok()
            })
        })
    };
    let (a, b) = tokio::join!(
        invoke(intent("work-a", Some(left))?),
        invoke(intent("work-b", Some(right))?)
    );
    let ((Ok((Admission::Fresh(_), Some(output))), Err(SupervisionError::Limit))
    | (Err(SupervisionError::Limit), Ok((Admission::Fresh(_), Some(output))))) = (a, b)
    else {
        return Err("only one task should reserve".into());
    };
    assert_eq!(output.await?, Some(()));
    assert_eq!(binds.load(Ordering::SeqCst), 1);
    assert_eq!(effects.load(Ordering::SeqCst), 1);
    stop.cancel();
    worker.await??;
    Ok(())
}

#[tokio::test]
async fn reserved_slots_release_on_cancel_and_recovery_without_erasing_receipts() -> Check {
    let store = Memory::new();
    let owner = owner()?;
    for index in 0..MAX_OWNER_RESULT_SLOTS {
        let request = intent(&format!("pending-{index}"), None)?;
        assert_eq!(
            store.admit(&owner, &request).await?,
            Admission::Fresh(request.execution().clone())
        );
    }
    let rejected = intent("other", None)?;
    assert!(matches!(
        store.admit(&owner, &rejected).await,
        Err(StoreError::ResultCapacity)
    ));
    let first = intent("pending-0", None)?;
    assert_eq!(
        store.admit(&owner, &first).await?,
        Admission::Replay(first.execution().clone())
    );
    store
        .change(&owner, first.execution(), Revision::new(0), Change::Cancel)
        .await?;
    assert!(matches!(
        store.admit(&owner, &rejected).await?,
        Admission::Fresh(_)
    ));
    assert!(matches!(
        store.admit(&owner, &intent("saturated", None)?).await,
        Err(StoreError::ResultCapacity)
    ));
    north_runtime::recover(
        &store,
        &owner,
        NonZeroUsize::new(MAX_OWNER_RESULT_SLOTS).ok_or("invalid recovery bound")?,
    )
    .await?;
    assert!(matches!(
        store.admit(&owner, &intent("spare", None)?).await?,
        Admission::Fresh(_)
    ));
    assert_eq!(
        store
            .read_retained(&owner, None, rejected.execution())
            .await?,
        RetainedStatus::Absent
    );
    assert_eq!(
        store.admit(&owner, &rejected).await?,
        Admission::Replay(rejected.execution().clone())
    );
    Ok(())
}
