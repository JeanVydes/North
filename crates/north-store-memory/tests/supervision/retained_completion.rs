//! Exercise retained settlement through the same parent behavior binder.
use super::*;
use north_runtime::{
    Admission, EncodedResult, ResultContract, RetainedStatus, supervisor::admit_behavior,
};
use std::num::NonZeroU64;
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
    let intent = request("retained")?;
    let id = intent.execution().clone();
    let (release, ready) = oneshot::channel();
    let value = encode(NonZeroU64::MAX)?;
    let contract = value.contract().clone();
    let (receipt, output) = admit_behavior(&runtime, &owner, intent.clone(), |_, _, scope| {
        let sender = scope.retain_result(contract.clone(), NonZeroU64::MAX)?;
        assert!(matches!(
            scope.retain_result(contract, NonZeroU64::MAX),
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
    assert_eq!(reader.read().await?, RetainedStatus::Ready(value));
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
async fn opted_in_but_expired_result_cannot_settle_completed() -> Check {
    tokio::time::timeout(Duration::from_secs(5), expired_completion()).await?
}

async fn expired_completion() -> Check {
    let (owner, _, _) = fixture()?;
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let (runtime, worker) =
        Supervisor::start(Memory::new(), &owner, one, one, stop.clone()).await?;
    let intent = request("expired")?;
    let id = intent.execution().clone();
    let result = encode(NonZeroU64::MIN)?;
    let (_, output) = admit_behavior(&runtime, &owner, intent, move |_, _, scope| {
        let sender = scope.retain_result(result.contract().clone(), NonZeroU64::MIN)?;
        Ok::<_, SupervisionError<std::convert::Infallible>>(async move {
            sender.stage(Box::new(42_u16.to_be_bytes())).ok()
        })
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

fn encode(expires_at: NonZeroU64) -> Result<EncodedResult, north_runtime::InvalidInput> {
    EncodedResult::new(
        ResultContract::new("answer-v1")?,
        Box::new(42_u16.to_be_bytes()),
        expires_at,
    )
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
    let intent = request("cancelled-result")?;
    let id = intent.execution().clone();
    let (staged, waiting) = oneshot::channel();
    let contract = ResultContract::new("answer-v1")?;
    let (_, output) = admit_behavior(&runtime, &owner, intent, |_, _, scope| {
        let sender = scope.retain_result(contract, NonZeroU64::MAX)?;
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
