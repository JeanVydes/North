//! Check the embeddable runtime through its public API, without the daemon.
use super::{
    Memory, ReceiptBarrier,
    contract::supervision::{
        DEADLINE, assert_open_cancellation, assert_supervision_contract,
        model::{self, Probe, final_usage, generation},
        owner, request,
    },
};
use north_runtime::{
    Admission, Cursor, ExecutionId, Observation, Outcome, Owner, State, Store,
    supervisor::{SupervisionError, Supervisor},
};
use std::{
    error::Error,
    num::NonZeroUsize,
    sync::{Arc, Mutex, atomic::Ordering, mpsc},
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn Error>>;

#[path = "embedded/incomplete.rs"]
mod incomplete;

#[tokio::test]
async fn embedded_memory_inference_orders_effects_and_replays_under_saturation() -> Check {
    let db = Memory::default();
    let check = db.clone();
    let user = owner("local")?;
    let id = request("key", "exact", "original")?.execution().clone();
    assert_supervision_contract(db, check_active(&check, &user, &id)).await?;
    assert_eq!(check.snapshot(&user, &id)?.usage(), &final_usage());
    Ok(())
}

#[tokio::test]
async fn cancellation_after_model_open_is_polled_is_indeterminate() -> Check {
    let db = Memory::default();
    let read = db.clone();
    let user = owner("local")?;
    let id = request("key", "exact", "original")?.execution().clone();
    assert_open_cancellation(db, check_active(&read, &user, &id)).await?;
    assert_eq!(
        read.snapshot(&user, &id)?.state(),
        State::Terminal(Outcome::Indeterminate)
    );
    Ok(())
}

fn check_active(db: &Memory, owner: &Owner, id: &ExecutionId) -> impl Fn() + use<> {
    let (db, owner, id) = (db.clone(), owner.clone(), id.clone());
    move || assert!(matches!(db.snapshot(&owner, &id), Ok(s) if s.state() == State::Active))
}

fn probe(db: &Memory, owner: &Owner, id: &ExecutionId) -> Check<Probe<impl Fn() + use<>>> {
    model::probe(check_active(db, owner, id))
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
