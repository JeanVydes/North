//! Native finish boundaries determine settlement without a second model call.
use super::{
    Check, Cursor, DEADLINE, Memory, NonZeroUsize, Observation, Ordering, Outcome, State, Store,
    SupervisionError, Supervisor, final_usage, generation, owner, probe, request,
};
use norte_core::{FinishReason, StreamEvent};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn eof_without_finish_is_indeterminate() -> Check {
    exercise(Vec::new(), Vec::new(), Outcome::Indeterminate).await
}

#[tokio::test]
async fn duplicate_finish_is_indeterminate() -> Check {
    let finish = StreamEvent::Finish(FinishReason::Stop);
    exercise(vec![finish.clone()], vec![finish], Outcome::Indeterminate).await
}

#[tokio::test]
async fn text_after_finish_is_indeterminate() -> Check {
    exercise(
        vec![StreamEvent::Finish(FinishReason::Stop)],
        vec![StreamEvent::TextDelta {
            index: 0,
            text: "too late".to_owned(),
        }],
        Outcome::Indeterminate,
    )
    .await
}

#[tokio::test]
async fn cancelled_finish_with_late_usage_stays_cancelled() -> Check {
    exercise(
        vec![
            StreamEvent::Finish(FinishReason::Cancelled),
            StreamEvent::Usage(final_usage()),
        ],
        Vec::new(),
        Outcome::Cancelled,
    )
    .await
}

async fn exercise(suffix: Vec<StreamEvent>, rejected: Vec<StreamEvent>, outcome: Outcome) -> Check {
    let db = Memory::default();
    let user = owner("local")?;
    let initial = request("key", "exact", "original")?;
    let id = initial.execution().clone();
    let mut model = probe(&db, &user, &id)?;
    let control = Arc::clone(&model.control);
    let mut accepted = vec![StreamEvent::TextStart { index: 0 }];
    accepted.extend(suffix);
    model.events = accepted.iter().cloned().chain(rejected).collect();
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let binding = north_runtime::supervisor::BoundModel::new(Arc::new(model), [1; 32]);
    let (runtime, worker) = Supervisor::start(db.clone(), &user, cap, cap, stop.clone()).await?;
    tokio::time::timeout(DEADLINE, async {
        assert_eq!(
            runtime
                .submit(&user, initial, binding.clone(), generation()?)
                .await?,
            id
        );
        control.release.notify_one();
        let events = accepted
            .into_iter()
            .map(|event| Observation::Inference(Box::new(event)));
        let mut cursor = Cursor::new(0);
        for expected in [Observation::Started]
            .into_iter()
            .chain(events)
            .chain([Observation::Terminal(outcome)])
        {
            let (next, actual) = runtime
                .observations()
                .next(&user, &id, cursor)
                .await?
                .ok_or("missing observation")?;
            assert_eq!(actual, expected);
            cursor = next;
        }
        let state = db.snapshot(&user, &id).await?;
        assert_eq!(state.state(), State::Terminal(outcome));
        if outcome == Outcome::Cancelled {
            assert_eq!(state.usage(), &final_usage());
        }
        assert_eq!(runtime.observations().next(&user, &id, cursor).await?, None);
        assert_eq!(
            runtime
                .submit(
                    &user,
                    request("key", "exact", "retry")?,
                    binding.clone(),
                    generation()?
                )
                .await?,
            id
        );
        stop.cancel();
        let drained = worker.await?;
        if outcome == Outcome::Cancelled {
            drained?;
        } else {
            assert!(matches!(
                drained,
                Err(SupervisionError::Inference(_) | SupervisionError::IncompleteInference)
            ));
        }
        assert_eq!(control.calls.load(Ordering::SeqCst), 1);
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn cancellation_after_model_open_is_polled_is_indeterminate() -> Check {
    let db = Memory::default();
    let user = owner("local")?;
    let initial = request("key", "exact", "original")?;
    let id = initial.execution().clone();
    let model = probe(&db, &user, &id)?;
    let control = Arc::clone(&model.control);
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let binding = north_runtime::supervisor::BoundModel::new(Arc::new(model), [1; 32]);
    let (runtime, worker) = Supervisor::start(db.clone(), &user, cap, cap, stop.clone()).await?;
    tokio::time::timeout(DEADLINE, async {
        assert_eq!(
            runtime
                .submit(&user, initial, binding.clone(), generation()?)
                .await?,
            id
        );
        // The model's open future signals from inside its body and waits for
        // release. Never release it: it may already have issued external I/O.
        control.entered.notified().await;
        runtime.cancel(&user, &id).await?;
        let (started, first) = runtime
            .observations()
            .next(&user, &id, Cursor::new(0))
            .await?
            .ok_or("missing start")?;
        assert_eq!(first, Observation::Started);
        let (settled, last) = runtime
            .observations()
            .next(&user, &id, started)
            .await?
            .ok_or("missing settlement")?;
        assert_eq!(last, Observation::Terminal(Outcome::Indeterminate));
        assert_eq!(
            db.snapshot(&user, &id).await?.state(),
            State::Terminal(Outcome::Indeterminate)
        );
        assert_eq!(
            runtime.observations().next(&user, &id, settled).await?,
            None
        );
        assert_eq!(
            runtime
                .submit(
                    &user,
                    request("key", "exact", "retry")?,
                    binding.clone(),
                    generation()?
                )
                .await?,
            id
        );
        stop.cancel();
        worker.await??;
        assert_eq!(control.calls.load(Ordering::SeqCst), 1);
        Ok(())
    })
    .await?
}
