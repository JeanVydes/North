//! Shared native inference witness; exercises the public production lifecycle.
#![cfg(target_os = "linux")]

use north_runtime::{
    Cursor, ExecutionId, Fingerprint, Observation, Outcome, Owner, PrincipalId, RequestKey,
    ScopeId, Store, Submission,
    supervisor::{BoundModel, SupervisionError, Supervisor},
};
use std::{
    num::NonZeroUsize,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub(crate) const DEADLINE: Duration = Duration::from_secs(5);
#[path = "supervision_parity/model.rs"]
mod model;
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
pub(crate) async fn assert_supervision_contract<S: Store + Send + Sync + 'static>(db: S) -> Check {
    let user = owner("local")?;
    let initial = request("key", "exact", "original")?;
    let id = initial.execution().clone();
    let provider = probe()?;
    let control = Arc::clone(&provider.control);
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let binding = BoundModel::new(Arc::new(provider), [1; 32]);
    let (runtime, worker) = Supervisor::start(db, &user, cap, cap, stop.clone()).await?;
    let result = tokio::time::timeout(DEADLINE, async {
        assert_eq!(
            runtime
                .submit(&user, initial, binding.clone(), generation()?)
                .await?,
            id
        );
        control.entered.notified().await;
        let (started, first) = runtime
            .observations()
            .next(&user, &id, Cursor::new(0))
            .await?
            .ok_or("missing start while the model is held")?;
        assert_eq!(first, Observation::Started);
        saturated(&runtime, &user, &id, &binding).await?;
        control.release.notify_one();
        trace(&runtime, &user, &id, started).await?;
        assert_eq!(control.calls.load(Ordering::SeqCst), 1);
        Ok(())
    })
    .await;
    stop.cancel();
    tokio::time::timeout(DEADLINE, worker).await???;
    result?
}

async fn saturated<S: Store + Send + Sync + 'static>(
    runtime: &Supervisor<S>,
    user: &Owner,
    id: &ExecutionId,
    binding: &BoundModel,
) -> Check {
    let prompt = generation()?;
    assert_eq!(
        &runtime
            .submit(
                user,
                request("key", "exact", "other-id")?,
                binding.clone(),
                prompt.clone()
            )
            .await?,
        id
    );
    assert!(matches!(
        runtime
            .submit(
                user,
                request("key", "changed", "other-id")?,
                binding.clone(),
                prompt.clone()
            )
            .await,
        Err(SupervisionError::Conflict)
    ));
    assert!(matches!(
        runtime
            .submit(
                user,
                request("new", "exact", "other-id")?,
                binding.clone(),
                prompt.clone()
            )
            .await,
        Err(SupervisionError::Limit)
    ));
    let mut wrong = generation()?;
    wrong.model = model("different")?;
    assert!(matches!(
        runtime
            .submit(
                user,
                request("key", "exact", "other-id")?,
                binding.clone(),
                wrong
            )
            .await,
        Err(SupervisionError::Binding)
    ));
    let mut input = generation()?;
    input.limits.max_parts = usize::MAX;
    assert!(matches!(
        runtime
            .submit(
                user,
                request("key", "exact", "other-id")?,
                binding.clone(),
                input
            )
            .await,
        Err(SupervisionError::Limits)
    ));
    let outside = owner("different-scope")?;
    assert!(matches!(
        runtime
            .submit(
                &outside,
                request("key", "exact", "foreign")?,
                binding.clone(),
                prompt
            )
            .await,
        Err(SupervisionError::Missing)
    ));
    assert!(matches!(
        runtime
            .observations()
            .next(&outside, id, Cursor::new(0))
            .await,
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
            .observations()
            .next(user, id, cursor)
            .await?
            .ok_or("missing lifecycle event")?;
        assert!(next > cursor);
        assert_eq!(actual, event);
        cursor = next;
    }
    assert_eq!(runtime.observations().next(user, id, cursor).await?, None);
    Ok(())
}

/// After the SDK open future is polled, cancellation cannot prove no effect.
pub(crate) async fn assert_open_cancellation<S: Store + Send + Sync + 'static>(db: S) -> Check {
    let user = owner("local")?;
    let initial = request("key", "exact", "original")?;
    let id = initial.execution().clone();
    let model = probe()?;
    let control = Arc::clone(&model.control);
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let binding = BoundModel::new(Arc::new(model), [1; 32]);
    let (runtime, worker) = Supervisor::start(db, &user, cap, cap, stop.clone()).await?;
    let result = tokio::time::timeout(DEADLINE, async {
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
        assert_eq!(control.calls.load(Ordering::SeqCst), 1);
        Ok(())
    })
    .await;
    stop.cancel();
    tokio::time::timeout(DEADLINE, worker).await???;
    result?
}

#[tokio::test]
async fn memory_runs_shared_native_supervision() -> Check {
    assert_supervision_contract(north_store_memory::Memory::new()).await?;
    assert_open_cancellation(north_store_memory::Memory::new()).await
}

#[cfg(feature = "stock-sqlite")]
#[tokio::test]
async fn sealed_sqlite_runs_shared_native_supervision() -> Check {
    use north_store_sql::sqlite_open::{provision, run};
    use std::os::unix::fs::PermissionsExt;
    let home = std::env::var_os("HOME").ok_or("private local home required")?;
    let temp = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(home)?;
    let ordered = temp.path().join("ordered.db");
    provision(ordered.clone()).await?;
    run(ordered, assert_supervision_contract).await??;
    let cancel = temp.path().join("cancel.db");
    provision(cancel.clone()).await?;
    run(cancel, assert_open_cancellation).await?
}
