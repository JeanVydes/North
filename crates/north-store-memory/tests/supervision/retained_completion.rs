//! Exercise retained settlement through the same parent behavior binder.
use super::*;
use north_runtime::{
    Admission, ResultContract, ResultTtl, RetainedStatus, RetentionPolicy,
    supervisor::admit_behavior,
};
use tokio::sync::oneshot;

#[tokio::test]
async fn dropped_receiver_keeps_one_atomic_completion() -> Check {
    tokio::time::timeout(Duration::from_secs(5), retained_completion()).await?
}

async fn retained_completion() -> Check {
    let (owner, _, model_calls) = fixture()?;
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let (runtime, worker) =
        Supervisor::start(Memory::new(), &owner, one, one, stop.clone()).await?;
    let intent = request("retained")?.with_retention(policy()?);
    let id = intent.execution().clone();
    let (release, ready) = oneshot::channel();
    let (receipt, output) = admit_behavior(&runtime, &owner, intent.clone(), |_, _, scope| {
        let sender = scope.retain_result()?;
        assert!(matches!(
            scope.retain_result(),
            Err(SupervisionError::Conflict)
        ));
        Ok::<_, SupervisionError<std::convert::Infallible>>(async move {
            ready.await.ok()?;
            sender.stage(Box::new(42_u16.to_be_bytes())).ok()?;
            Some(42_u16)
        })
    })
    .await?;
    assert_eq!(receipt, Admission::Fresh(id.clone()));
    drop(output.ok_or("no transient receiver")?);
    let revoked = CancellationToken::new();
    let reader = runtime.retained_result_reader(&owner, None, id.clone(), revoked.clone())?;
    assert_eq!(reader.read().await?, RetainedStatus::Pending);
    release.send(()).map_err(|()| "parent stopped")?;
    assert_terminal(&runtime, &owner, &id, Outcome::Completed).await?;
    let RetainedStatus::Ready(result) = reader.read().await? else {
        return Err("missing retained result".into());
    };
    assert_eq!(result.bytes(), 42_u16.to_be_bytes());
    assert_eq!(result.contract(), policy()?.contract());
    let (replay, no_receiver) = admit_behavior(&runtime, &owner, intent, |_, _, _| {
        Err::<std::future::Ready<Option<u16>>, ()>(())
    })
    .await?;
    assert_eq!(replay, Admission::Replay(id.clone()));
    assert!(no_receiver.is_none());
    let outsider = Owner::new(PrincipalId::new("other")?, owner.scope().clone());
    assert!(matches!(
        runtime.retained_result_reader(&outsider, None, id.clone(), CancellationToken::new()),
        Err(SupervisionError::Missing)
    ));
    stop.cancel();
    worker.await??;
    revoked.cancel();
    assert!(matches!(
        reader.read().await,
        Err(SupervisionError::Missing)
    ));
    assert_eq!(model_calls.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn opted_in_but_missing_result_cannot_settle_completed() -> Check {
    tokio::time::timeout(Duration::from_secs(5), missing_completion()).await?
}

async fn missing_completion() -> Check {
    let (owner, _, _) = fixture()?;
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let (runtime, worker) =
        Supervisor::start(Memory::new(), &owner, one, one, stop.clone()).await?;
    let intent = request("missing-result")?.with_retention(policy()?);
    let id = intent.execution().clone();
    let (_, output) = admit_behavior(&runtime, &owner, intent, move |_, _, scope| {
        let sender = scope.retain_result()?;
        Ok::<_, SupervisionError<std::convert::Infallible>>(async move { drop(sender) })
    })
    .await?;
    assert!(output.ok_or("missing receiver")?.await.is_err());
    assert_terminal(&runtime, &owner, &id, Outcome::Failed).await?;
    assert_eq!(
        runtime
            .retained_result_reader(&owner, None, id.clone(), CancellationToken::new())?
            .read()
            .await?,
        RetainedStatus::Absent
    );
    stop.cancel();
    worker.await??;
    Ok(())
}

fn policy() -> Result<RetentionPolicy, north_runtime::InvalidInput> {
    Ok(RetentionPolicy::new(
        ResultContract::new("answer", std::num::NonZeroU32::MIN)?,
        ResultTtl::new(60_000)?,
        std::num::NonZeroUsize::MIN.saturating_add(16_383),
    ))
}

async fn assert_terminal(
    runtime: &Supervisor<Memory>,
    owner: &Owner,
    id: &ExecutionId,
    outcome: Outcome,
) -> Check {
    let reader = runtime.observations();
    let (start, _) = reader
        .next(owner, id, Cursor::new(0))
        .await?
        .ok_or("no start")?;
    let (_, terminal) = reader
        .next(owner, id, start)
        .await?
        .ok_or("no settlement")?;
    assert_eq!(terminal, Observation::Terminal(outcome));
    Ok(())
}

#[tokio::test]
async fn cancelled_parent_never_publishes_a_staged_value() -> Check {
    tokio::time::timeout(Duration::from_secs(5), cancelled_completion()).await?
}

async fn cancelled_completion() -> Check {
    let (owner, _, _) = fixture()?;
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let (runtime, worker) =
        Supervisor::start(Memory::new(), &owner, one, one, stop.clone()).await?;
    let intent = request("cancelled-result")?.with_retention(policy()?);
    let id = intent.execution().clone();
    let (staged, waiting) = oneshot::channel();
    let (_, output) = admit_behavior(&runtime, &owner, intent, |_, _, scope| {
        let sender = scope.retain_result()?;
        Ok::<_, SupervisionError<std::convert::Infallible>>(async move {
            let sent = sender.stage(Box::new(42_u16.to_be_bytes())).is_ok();
            let _ = staged.send(sent);
            std::future::pending::<()>().await;
        })
    })
    .await?;
    assert!(waiting.await?);
    let reader =
        runtime.retained_result_reader(&owner, None, id.clone(), CancellationToken::new())?;
    assert_eq!(reader.read().await?, RetainedStatus::Pending);
    runtime.cancel(&owner, &id).await?;
    assert!(output.ok_or("missing output")?.await.is_err());
    assert_terminal(&runtime, &owner, &id, Outcome::Indeterminate).await?;
    assert_eq!(reader.read().await?, RetainedStatus::Absent);
    stop.cancel();
    worker.await??;
    Ok(())
}

#[tokio::test]
async fn retention_cannot_be_enabled_during_binding_or_applied_to_inference() -> Check {
    let (owner, provider, calls) = fixture()?;
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let baseline = ModelRequest::new(provider.model.clone(), messages());
    let bound = north_runtime::supervisor::BoundModel::new(Arc::new(provider), [1; 32]);
    let (runtime, worker) =
        Supervisor::start(Memory::new(), &owner, one, one, stop.clone()).await?;
    let retained = request("unsupported-retained-inference")?.with_retention(policy()?);
    assert!(matches!(
        runtime.submit(&owner, retained, bound, baseline).await,
        Err(SupervisionError::Binding)
    ));
    let (_, transient) = admit_behavior(
        &runtime,
        &owner,
        request("ordinary-behavior")?,
        |_, _, scope| {
            assert!(matches!(
                scope.retain_result(),
                Err(SupervisionError::Binding)
            ));
            Ok::<_, ()>(std::future::ready(42))
        },
    )
    .await?;
    assert_eq!(transient.ok_or("missing transient output")?.await?, 42);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    stop.cancel();
    worker.await??;
    Ok(())
}
