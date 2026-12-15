//! A consumer can issue sequential calls without authority over arbitrary executions.
use super::*;
use north_runtime::Admission;
use north_runtime::supervisor::admit_behavior;

#[tokio::test]
async fn only_fresh_children_return_native_results_and_revocation_blocks_reuse() -> Check {
    tokio::time::timeout(Duration::from_secs(5), use_children()).await?
}

async fn use_children() -> Check {
    let (owner, provider, calls) = fixture()?;
    let model = provider.model.clone();
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let binding = BoundModel::new(Arc::new(provider), [1; 32]);
    let (runtime, worker) =
        Supervisor::start(Memory::new(), &owner, one, one, stop.clone()).await?;
    let parent = request("parent")?;
    let id = parent.execution().clone();
    let child = |key: &str| -> Check<Submission> {
        Ok(Submission::new(
            None,
            RequestKey::new(key)?,
            Fingerprint::new(key)?,
            ExecutionId::new(key)?,
        ))
    };
    let first = child("first")?;
    let second = child("second")?;
    let revoke = CancellationToken::new();
    let trigger = revoke.clone();
    let (receipt, output) = admit_behavior(&runtime, &owner, parent, move |_, _, scope| {
        let mut inference = scope.inference(revoke, move |input| {
            if input.messages == messages() {
                Ok((first.clone(), binding.clone()))
            } else {
                Ok((second.clone(), binding.clone()))
            }
        });
        Ok::<_, ()>(async move {
            let input = || ModelRequest::new(model.clone(), messages());
            let (one, fold) = inference.infer(input()).await.ok()?;
            assert_eq!(fold.finish_reason, Some(FinishReason::Length));
            assert_eq!(fold.usage.output_tokens, Some(7));
            assert!(matches!(
                inference.infer(input()).await,
                Err(SupervisionError::Conflict)
            ));
            let next =
                ModelRequest::new(model.clone(), vec![Message::user("follow up after length")]);
            let (two, _) = inference.infer(next).await.ok()?;
            trigger.cancel();
            assert!(matches!(
                inference.infer(input()).await,
                Err(SupervisionError::Missing)
            ));
            Some((one, two))
        })
    })
    .await?;
    assert_eq!(receipt, Admission::Fresh(id));
    let (first, second) = output.ok_or("no output")?.await?.ok_or("child failed")?;
    assert_ne!(first, second);
    for execution in [&first, &second] {
        assert_eq!(
            assert_trace(&runtime.observations(), &owner, execution).await?,
            FinishReason::Length
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    stop.cancel();
    worker.await??;
    Ok(())
}

struct Pending(Provider, Arc<tokio::sync::Notify>);

#[async_trait::async_trait]
impl Model for Pending {
    fn reference(&self) -> &ModelRef {
        self.0.reference()
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        self.0.capabilities()
    }
    fn continuity(&self) -> &dyn ContinuityAdapter {
        self.0.continuity()
    }
    async fn stream(&self, _: ModelRequest) -> norte_core::Result<ModelStream> {
        self.1.notify_one();
        std::future::pending().await
    }
}

#[tokio::test]
async fn parent_cancellation_propagates_to_an_active_generation() -> Check {
    tokio::time::timeout(Duration::from_secs(5), cancel_child()).await?
}

async fn cancel_child() -> Check {
    let (owner, provider, _) = fixture()?;
    let input = ModelRequest::new(provider.model.clone(), messages());
    let called = Arc::new(tokio::sync::Notify::new());
    let model = Pending(provider, called.clone());
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let binding = BoundModel::new(Arc::new(model), [1; 32]);
    let (runtime, worker) =
        Supervisor::start(Memory::new(), &owner, one, one, stop.clone()).await?;
    let parent = request("parent")?;
    let parent_id = parent.execution().clone();
    let child_id = ExecutionId::new("pending")?;
    let child = Submission::new(
        None,
        RequestKey::new("pending")?,
        Fingerprint::new("native")?,
        child_id.clone(),
    );
    let (_, output) = admit_behavior(&runtime, &owner, parent, move |_, _, scope| {
        let mut inference = scope.inference(CancellationToken::new(), move |_| {
            Ok((child.clone(), binding.clone()))
        });
        Ok::<_, ()>(async move {
            let _result = inference.infer(input).await;
        })
    })
    .await?;
    called.notified().await;
    runtime.cancel(&owner, &parent_id).await?;
    assert!(output.ok_or("missing output channel")?.await.is_err());
    let reader = runtime.observations();
    let terminal = reader
        .next(&owner, &child_id, Cursor::new(1))
        .await?
        .ok_or("missing child settlement")?;
    assert_eq!(terminal.1, Observation::Terminal(Outcome::Indeterminate));
    stop.cancel();
    worker.await??;
    Ok(())
}
