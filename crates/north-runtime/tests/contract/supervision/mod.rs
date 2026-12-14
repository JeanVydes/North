//! Shared native inference witness; exercises the public production lifecycle.
use north_runtime::{
    Cursor, ExecutionId, Fingerprint, Observation, Outcome, Owner, PrincipalId, RequestKey,
    ScopeId, Store, Submission,
    supervisor::{SupervisionError, Supervisor},
};
use std::{
    num::NonZeroUsize,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;
pub(crate) const DEADLINE: Duration = Duration::from_secs(5);
pub(crate) mod model;
use model::{events, generation, model, probe};

pub(crate) fn owner(scope: &str) -> Check<Owner> {
    Ok(Owner::new(
        PrincipalId::new("consumer")?,
        ScopeId::new(scope)?,
    ))
}

pub(crate) fn request(key: &str, fp: &str, id: &str) -> Check<Submission> {
    Ok(Submission::new(
        None,
        RequestKey::new(key)?,
        Fingerprint::new(fp)?,
        ExecutionId::new(id)?,
    ))
}

/// Exercise the same authorized lifecycle and fixture stream for each store.
pub(crate) async fn assert_supervision_contract<S: Store + Send + Sync + 'static>(
    db: S,
    check_start: impl Fn() + Send + Sync + 'static,
) -> Check {
    let user = owner("local")?;
    let initial = request("key", "exact", "original")?;
    let id = initial.execution().clone();
    let provider = probe(check_start)?;
    let control = Arc::clone(&provider.control);
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let (runtime, worker) = Supervisor::start(db, provider, &user, cap, cap, stop.clone()).await?;
    tokio::time::timeout(DEADLINE, async {
        assert_eq!(runtime.submit(&user, initial, generation()?).await?, id);
        control.entered.notified().await;
        let (started, first) = runtime
            .next(&user, &id, Cursor::new(0))
            .await?
            .ok_or("missing start while the model is held")?;
        assert_eq!(first, Observation::Started);
        saturated(&runtime, &user, &id).await?;
        control.release.notify_one();
        trace(&runtime, &user, &id, started).await?;
        assert_eq!(control.calls.load(Ordering::SeqCst), 1);
        stop.cancel();
        worker.await??;
        Ok(())
    })
    .await?
}

async fn saturated<S: Store + Send + Sync + 'static>(
    runtime: &Supervisor<S>,
    user: &Owner,
    id: &ExecutionId,
) -> Check {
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

async fn trace<S: Store + Send + Sync + 'static>(
    runtime: &Supervisor<S>,
    user: &Owner,
    id: &ExecutionId,
    mut cursor: Cursor,
) -> Check {
    let native = events().map(|event| Observation::Inference(Box::new(event)));
    for event in native
        .into_iter()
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

/// After the SDK open future is polled, cancellation cannot prove no effect.
pub(crate) async fn assert_open_cancellation<S: Store + Send + Sync + 'static>(
    db: S,
    check_start: impl Fn() + Send + Sync + 'static,
) -> Check {
    let user = owner("local")?;
    let initial = request("key", "exact", "original")?;
    let id = initial.execution().clone();
    let model = probe(check_start)?;
    let control = Arc::clone(&model.control);
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let (runtime, worker) = Supervisor::start(db, model, &user, cap, cap, stop.clone()).await?;
    tokio::time::timeout(DEADLINE, async {
        assert_eq!(runtime.submit(&user, initial, generation()?).await?, id);
        // The model's open future signals from inside its body and waits for
        // release. Never release it: it may already have issued external I/O.
        control.entered.notified().await;
        runtime.cancel(&user, &id).await?;
        let (started, first) = runtime
            .next(&user, &id, Cursor::new(0))
            .await?
            .ok_or("missing start")?;
        assert_eq!(first, Observation::Started);
        let (settled, last) = runtime
            .next(&user, &id, started)
            .await?
            .ok_or("missing settlement")?;
        assert_eq!(last, Observation::Terminal(Outcome::Indeterminate));
        assert_eq!(runtime.next(&user, &id, settled).await?, None);
        assert_eq!(
            runtime
                .submit(&user, request("key", "exact", "retry")?, generation()?)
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
