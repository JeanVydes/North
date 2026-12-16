//! Held-store witnesses for cancellation ownership and progress.
use super::{
    Arc, Check, Cursor, DEADLINE, Duration, Error, Memory, Mutex, NonZeroUsize, Notify,
    Observation, Ordering, Outcome, ReceiptBarrier, State, Store, Supervisor, generation, mpsc,
    owner, probe, request,
};
use tokio_util::sync::CancellationToken;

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
    let binding = north_runtime::supervisor::BoundModel::new(Arc::new(provider), [1; 32]);
    let (runtime, worker) = Supervisor::start(db.clone(), &user, cap, cap, stop.clone()).await?;
    let result = tokio::time::timeout(DEADLINE, async {
        assert_eq!(
            runtime
                .submit(&user, initial, binding.clone(), generation()?)
                .await?,
            id
        );
        control.entered.notified().await;
        let (caller, target, cancelling) = (user.clone(), id.clone(), runtime.clone());
        let waiter = tokio::spawn(async move { cancelling.cancel(&caller, &target).await });
        let reached =
            tokio::time::timeout(Duration::from_secs(2), barrier.waiting.notified()).await;
        waiter.abort();
        assert!(matches!(waiter.await, Err(error) if error.is_cancelled()));
        reached?;
        assert_eq!(db.snapshot(&user, &id).await?.state(), State::Cancelling);
        release.send(())?;
        let (cursor, first) = runtime
            .observations()
            .next(&user, &id, Cursor::new(0))
            .await?
            .ok_or("missing start")?;
        assert_eq!(first, Observation::Started);
        let (_, terminal) = runtime
            .observations()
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

#[tokio::test]
async fn cancellation_progresses_during_an_unrelated_admission() -> Check {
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
    let cap = NonZeroUsize::new(2).ok_or("invalid test capacity")?;
    let binding = north_runtime::supervisor::BoundModel::new(Arc::new(provider), [1; 32]);
    let (runtime, worker) = Supervisor::start(db.clone(), &user, cap, cap, stop.clone()).await?;

    let result = tokio::time::timeout(DEADLINE, async {
        // Only the subsequent admission stays paused.
        release.send(())?;
        assert_eq!(
            runtime
                .submit(&user, initial, binding.clone(), generation()?)
                .await?,
            id
        );
        barrier.waiting.notified().await;
        control.entered.notified().await;
        let other = request("other", "exact", "other")?;
        let (second, owner) = (runtime.clone(), user.clone());
        let prompt = generation()?;
        let waiter =
            tokio::spawn(
                async move { second.submit(&owner, other, binding.clone(), prompt).await },
            );
        barrier.waiting.notified().await;
        let evidence = tokio::time::timeout(Duration::from_secs(2), async {
            runtime.cancel(&user, &id).await?;
            let (cursor, first) = runtime
                .observations()
                .next(&user, &id, Cursor::new(0))
                .await?
                .ok_or("missing start")?;
            assert_eq!(first, Observation::Started);
            let (_, terminal) = runtime
                .observations()
                .next(&user, &id, cursor)
                .await?
                .ok_or("missing terminal")?;
            assert_eq!(terminal, Observation::Terminal(Outcome::Indeterminate));
            assert!(!waiter.is_finished());
            assert_eq!(control.calls.load(Ordering::SeqCst), 1);
            Ok::<_, Box<dyn Error>>(())
        })
        .await;
        stop.cancel();
        release.send(())?;
        waiter.await??;
        evidence?
    })
    .await;
    drop(release);
    stop.cancel();
    tokio::time::timeout(DEADLINE, worker).await???;
    result?
}

#[tokio::test]
async fn committed_cancel_wins_over_in_flight_result_cas() -> Check {
    tokio::time::timeout(DEADLINE, cancel_before_result_cas()).await?
}

async fn cancel_before_result_cas() -> Check {
    use north_runtime::{
        ResultContract, ResultTtl, RetentionPolicy,
        supervisor::{SupervisionError, admit_behavior},
    };
    let (release, unblock) = mpsc::channel();
    let barrier = Arc::new(ReceiptBarrier {
        waiting: Notify::new(),
        release: Mutex::new(unblock),
    });
    let db = Memory::pause_result(Arc::clone(&barrier));
    let user = owner("local")?;
    let initial = request("result", "result-v1", "original")?;
    let id = initial.execution().clone();
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let (runtime, worker) = Supervisor::start(db.clone(), &user, cap, cap, stop.clone()).await?;
    let policy = RetentionPolicy::new(
        ResultContract::new("result", std::num::NonZeroU32::MIN)?,
        ResultTtl::new(1000)?,
        std::num::NonZeroUsize::MIN.saturating_add(16_383),
    );
    let initial = initial.with_retention(policy);
    let (_, transient) = admit_behavior(&runtime, &user, initial, |_, _, scope| {
        let result = scope.retain_result()?;
        Ok::<_, SupervisionError<std::convert::Infallible>>(async move {
            result.stage(Box::new(42_u16.to_be_bytes())).ok()
        })
    })
    .await?;
    barrier.waiting.notified().await;
    runtime.cancel(&user, &id).await?;
    assert_eq!(db.snapshot(&user, &id).await?.state(), State::Cancelling);
    release.send(())?;
    assert!(transient.ok_or("missing transient result")?.await.is_err());
    assert_eq!(
        db.snapshot(&user, &id).await?.state(),
        State::Terminal(Outcome::Indeterminate)
    );
    let terminal = db
        .next(&user, &id, Cursor::new(1))
        .await?
        .ok_or("missing terminal record")?;
    assert_eq!(terminal.1, Observation::Terminal(Outcome::Indeterminate));
    stop.cancel();
    worker.await??;
    Ok(())
}
