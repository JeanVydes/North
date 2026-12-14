//! Check the embeddable runtime through its public API, without the daemon.
use super::{Memory, ReceiptBarrier};
use north_runtime::{
    Admission, Cursor, ExecutionId, Fingerprint, Observation, Outcome, Owner, PrincipalId,
    RequestKey, ScopeId, State, Store, Submission,
    supervisor::{SupervisionError, Supervisor},
};
use std::{
    error::Error,
    num::NonZeroUsize,
    sync::{Arc, Mutex, atomic::Ordering, mpsc},
    time::Duration,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn Error>>;
const DEADLINE: Duration = Duration::from_secs(5);

#[path = "embedded/incomplete.rs"]
mod incomplete;
#[path = "embedded/model.rs"]
mod model;
use model::{events, final_usage, generation, model, probe};

fn owner(scope: &str) -> Check<Owner> {
    Ok(Owner::new(
        PrincipalId::new("consumer")?,
        ScopeId::new(scope)?,
    ))
}

fn request(key: &str, fp: &str, id: &str) -> Check<Submission> {
    Ok(Submission::new(
        None,
        RequestKey::new(key)?,
        Fingerprint::new(fp)?,
        ExecutionId::new(id)?,
    ))
}

#[tokio::test]
async fn embedded_memory_inference_orders_effects_and_replays_under_saturation() -> Check {
    let db = Memory::default();
    let user = owner("local")?;
    let initial = request("key", "exact", "original")?;
    let id = initial.execution().clone();
    let provider = probe(&db, &user, &id)?;
    let control = Arc::clone(&provider.control);
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let (runtime, worker) =
        Supervisor::start(db.clone(), provider, &user, cap, cap, stop.clone()).await?;
    tokio::time::timeout(DEADLINE, async {
        assert_eq!(runtime.submit(&user, initial, generation()?).await?, id);
        control.entered.notified().await;
        saturated(&runtime, &user, &id).await?;
        control.release.notify_one();
        trace(&runtime, &user, &id).await?;
        assert_eq!(db.snapshot(&user, &id)?.usage(), &final_usage());
        assert_eq!(control.calls.load(Ordering::SeqCst), 1);
        stop.cancel();
        worker.await??;
        Ok(())
    })
    .await?
}

async fn saturated(runtime: &Supervisor<Memory>, user: &Owner, id: &ExecutionId) -> Check {
    let prompt = generation()?;
    assert_eq!(
        &runtime
            .submit(user, request("key", "exact", "other-id")?, prompt.clone())
            .await?,
        id
    );
    assert!(matches!(
        runtime
            .submit(user, request("key", "changed", "other-id")?, prompt.clone())
            .await,
        Err(SupervisionError::Conflict)
    ));
    assert!(matches!(
        runtime
            .submit(user, request("new", "exact", "other-id")?, prompt.clone())
            .await,
        Err(SupervisionError::Limit)
    ));
    let mut wrong = generation()?;
    wrong.model = model("different")?;
    assert!(matches!(
        runtime
            .submit(user, request("key", "exact", "other-id")?, wrong)
            .await,
        Err(SupervisionError::Binding)
    ));
    let mut input = generation()?;
    input.limits.max_parts = usize::MAX;
    assert!(matches!(
        runtime
            .submit(user, request("key", "exact", "other-id")?, input)
            .await,
        Err(SupervisionError::Limits)
    ));
    let outside = owner("different-scope")?;
    assert!(matches!(
        runtime
            .submit(&outside, request("key", "exact", "foreign")?, prompt)
            .await,
        Err(SupervisionError::Missing)
    ));
    assert!(matches!(
        runtime.next(&outside, id, Cursor::new(0)).await,
        Err(SupervisionError::Missing)
    ));
    Ok(())
}

async fn trace(runtime: &Supervisor<Memory>, user: &Owner, id: &ExecutionId) -> Check {
    let mut cursor = Cursor::new(0);
    let native = events().map(|event| Observation::Inference(Box::new(event)));
    for event in [Observation::Started]
        .into_iter()
        .chain(native)
        .chain([Observation::Terminal(Outcome::Completed)])
    {
        let (next, actual) = runtime
            .next(user, id, cursor)
            .await?
            .ok_or("missing lifecycle event")?;
        assert!(next > cursor);
        assert_eq!(actual, event);
        cursor = next;
    }
    assert_eq!(runtime.next(user, id, cursor).await?, None);
    Ok(())
}

#[tokio::test]
async fn rejected_start_and_orphan_do_not_issue_or_wait_for_inference() -> Check {
    let db = Memory::default();
    db.reject_start();
    let user = owner("local")?;
    let initial = request("key", "exact", "original")?;
    let id = initial.execution().clone();
    let provider = probe(&db, &user, &id)?;
    let control = Arc::clone(&provider.control);
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let (runtime, worker) =
        Supervisor::start(db.clone(), provider, &user, cap, cap, stop.clone()).await?;
    tokio::time::timeout(DEADLINE, async {
        let orphan = request("new", "exact", "orphan")?;
        assert_eq!(
            db.admit(&user, &orphan)?,
            Admission::Fresh(orphan.execution().clone())
        );
        assert!(matches!(
            runtime
                .next(&user, orphan.execution(), Cursor::new(0))
                .await,
            Err(SupervisionError::Unknown)
        ));
        assert_eq!(runtime.submit(&user, initial, generation()?).await?, id);
        assert!(matches!(
            runtime.next(&user, &id, Cursor::new(0)).await,
            Err(SupervisionError::Unknown)
        ));
        assert_eq!(db.snapshot(&user, &id)?.state(), State::Admitted);
        assert_eq!(control.calls.load(Ordering::SeqCst), 0);
        stop.cancel();
        worker.await??;
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn shutdown_between_admission_and_start_cancels_without_send() -> Check {
    let (release, unblock) = mpsc::channel();
    let barrier = Arc::new(ReceiptBarrier {
        waiting: Notify::new(),
        release: Mutex::new(unblock),
    });
    let db = Memory::pause_admission(Arc::clone(&barrier));
    let user = owner("local")?;
    let initial = request("key", "exact", "original")?;
    let id = initial.execution().clone();
    let provider = probe(&db, &user, &id)?;
    let control = Arc::clone(&provider.control);
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let (runtime, worker) =
        Supervisor::start(db.clone(), provider, &user, cap, cap, stop.clone()).await?;
    let submitter = runtime.clone();
    let caller = user.clone();
    let prompt = generation()?;
    let submit = tokio::spawn(async move { submitter.submit(&caller, initial, prompt).await });
    tokio::time::timeout(DEADLINE, async {
        barrier.waiting.notified().await;
        assert_eq!(db.snapshot(&user, &id)?.state(), State::Admitted);
        stop.cancel();
        release.send(())?;
        assert_eq!(submit.await??, id);
        worker.await??;
        let (_, event) = db
            .next(&user, &id, Cursor::new(0))?
            .ok_or("missing cancellation")?;
        assert_eq!(event, Observation::Terminal(Outcome::Cancelled));
        assert_eq!(control.calls.load(Ordering::SeqCst), 0);
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn dropped_cancellation_caller_does_not_strand_committed_request() -> Check {
    let (release, unblock) = mpsc::channel();
    let barrier = Arc::new(ReceiptBarrier {
        waiting: Notify::new(),
        release: Mutex::new(unblock),
    });
    let db = Memory::pause_cancel(Arc::clone(&barrier));
    let user = owner("local")?;
    let initial = request("key", "exact", "original")?;
    let id = initial.execution().clone();
    let provider = probe(&db, &user, &id)?;
    let control = Arc::clone(&provider.control);
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let (runtime, worker) =
        Supervisor::start(db.clone(), provider, &user, cap, cap, stop.clone()).await?;
    let result = tokio::time::timeout(DEADLINE, async {
        assert_eq!(runtime.submit(&user, initial, generation()?).await?, id);
        control.entered.notified().await;
        let (caller, target, cancelling) = (user.clone(), id.clone(), runtime.clone());
        let waiter = tokio::spawn(async move { cancelling.cancel(&caller, &target).await });
        let reached =
            tokio::time::timeout(Duration::from_secs(2), barrier.waiting.notified()).await;
        waiter.abort();
        assert!(matches!(waiter.await, Err(error) if error.is_cancelled()));
        reached?;
        assert_eq!(db.snapshot(&user, &id)?.state(), State::Cancelling);
        release.send(())?;
        let (cursor, first) = runtime
            .next(&user, &id, Cursor::new(0))
            .await?
            .ok_or("missing start")?;
        assert_eq!(first, Observation::Started);
        let (_, terminal) = runtime
            .next(&user, &id, cursor)
            .await?
            .ok_or("missing terminal")?;
        assert_eq!(terminal, Observation::Terminal(Outcome::Indeterminate));
        assert_eq!(control.calls.load(Ordering::SeqCst), 1);
        Ok::<_, Box<dyn Error>>(())
    })
    .await;
    // Shutdown is cleanup, never what makes the assertion above pass.
    drop(release);
    stop.cancel();
    tokio::time::timeout(DEADLINE, worker).await???;
    result?
}
