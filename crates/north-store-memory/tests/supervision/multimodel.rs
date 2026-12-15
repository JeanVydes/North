//! A host resolves two grants for one execution without exposing either model.
use super::*;
use norte_core::{ContinuityScope, ContinuityToken, Part, WireFamily};
use north_runtime::supervisor::admit_behavior;
use tokio::sync::Barrier;

struct Paired(Provider, Arc<Barrier>);

#[async_trait::async_trait]
impl Model for Paired {
    fn reference(&self) -> &ModelRef {
        self.0.reference()
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        self.0.capabilities()
    }
    fn continuity(&self) -> &dyn ContinuityAdapter {
        self.0.continuity()
    }
    async fn stream(&self, input: ModelRequest) -> norte_core::Result<ModelStream> {
        // Neither provider may return until both have entered the same barrier.
        self.1.wait().await;
        self.0.stream(input).await
    }
}

fn child(key: &str) -> Check<Submission> {
    Ok(Submission::new(
        None,
        RequestKey::new(key)?,
        Fingerprint::new("same-input")?,
        ExecutionId::new(key)?,
    ))
}

#[tokio::test]
async fn concurrent_models_share_one_behavior_without_sharing_receipts() -> Check {
    tokio::time::timeout(Duration::from_secs(5), paired()).await?
}

async fn paired() -> Check {
    let (owner, first, left_calls) = fixture()?;
    let (_, mut second, right_calls) = fixture()?;
    second.model = ModelRef::new(ProviderId::new("second")?, ModelId::new("other")?);
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::new(2).ok_or("invalid capacity")?;
    let (runtime, worker) =
        Supervisor::start(Memory::new(), &owner, cap, cap, stop.clone()).await?;
    let barrier = Arc::new(Barrier::new(2));
    let port = Arc::new(Paired(first, barrier.clone()));
    let left = BoundModel::new(port.clone(), [1; 32]);
    let right = BoundModel::new(Arc::new(Paired(second, barrier)), [1; 32]);
    let alternate = BoundModel::new(port, [2; 32]);
    let left_id = child("left")?;
    let right_id = child("right")?;
    let a = left.clone();
    let b = right.clone();
    let (_, output) = admit_behavior(&runtime, &owner, request("parent")?, move |_, _, scope| {
        let first = ModelRequest::new(a.reference().clone(), messages());
        let second = ModelRequest::new(b.reference().clone(), messages());
        let mut x = scope.inference(CancellationToken::new(), move |_| {
            Ok((left_id.clone(), a.clone()))
        });
        let mut y = scope.inference(CancellationToken::new(), move |_| {
            Ok((right_id.clone(), b.clone()))
        });
        Ok::<_, ()>(async move {
            let (x, y) = tokio::join!(x.infer(first), y.infer(second));
            Some((x.ok()?.0, y.ok()?.0))
        })
    })
    .await?;
    let (x, y) = output
        .ok_or("missing output")?
        .await?
        .ok_or("missing child")?;
    assert_ne!(x, y);
    for (id, binding) in [(&x, &left), (&y, &right)] {
        assert_trace(&runtime.observations(), &owner, id).await?;
        let input = ModelRequest::new(binding.reference().clone(), messages());
        let replay = runtime
            .submit(&owner, child(id.as_str())?, binding.clone(), input)
            .await?;
        assert_eq!(&replay, id);
    }
    reject_mismatch(&runtime, &owner, &left, right, alternate).await?;
    assert_eq!(left_calls.load(Ordering::SeqCst), 1);
    assert_eq!(right_calls.load(Ordering::SeqCst), 1);
    stop.cancel();
    worker.await??;
    Ok(())
}

async fn reject_mismatch(
    runtime: &Supervisor<Memory>,
    owner: &Owner,
    left: &BoundModel,
    right: BoundModel,
    alternate: BoundModel,
) -> Check {
    let target = right.reference().clone();
    let input = ModelRequest::new(target.clone(), messages());
    assert!(matches!(
        runtime
            .submit(owner, child("left")?, left.clone(), input)
            .await,
        Err(SupervisionError::Binding)
    ));
    let mut history = Message::assistant("prior reply");
    let Some(Part::Text(text)) = history.parts.first_mut() else {
        return Err("no text".into());
    };
    text.continuity = Some(ContinuityToken::new(
        WireFamily::new("test.wire")?,
        ContinuityScope::Exact(left.reference().clone()),
        1,
        b"opaque".to_vec(),
    ));
    let mut nested = norte_core::ToolResultPart::text(norte_core::CallId::new(), "reply");
    nested.parts.clone_from(&history.parts);
    for message in [history, Message::tool(vec![nested])] {
        let incompatible = ModelRequest::new(target.clone(), vec![message]);
        assert!(matches!(
            runtime
                .submit(owner, child("bad")?, right.clone(), incompatible)
                .await,
            Err(SupervisionError::Binding)
        ));
    }
    for other in [right, alternate] {
        let input = ModelRequest::new(other.reference().clone(), messages());
        assert!(matches!(
            runtime.submit(owner, child("left")?, other, input).await,
            Err(SupervisionError::Conflict)
        ));
    }
    Ok(())
}

#[tokio::test]
async fn model_free_supervisor_executes_a_standalone_behavior() -> Check {
    let owner = Owner::new(PrincipalId::new("consumer")?, ScopeId::new("local")?);
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let (runtime, worker) =
        Supervisor::start(Memory::new(), &owner, one, one, stop.clone()).await?;
    let (_, out) = admit_behavior(&runtime, &owner, request("behavior")?, |_, _, _| {
        Ok::<_, ()>(std::future::ready(42u16))
    })
    .await?;
    assert_eq!(out.ok_or("missing result")?.await?, 42);
    stop.cancel();
    worker.await??;
    Ok(())
}

#[tokio::test]
async fn one_grant_can_use_two_authorized_bindings_in_sequence() -> Check {
    let (owner, first, left_calls) = fixture()?;
    let (_, mut second, right_calls) = fixture()?;
    second.model = ModelRef::new(ProviderId::new("second")?, ModelId::new("other")?);
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let (runtime, worker) =
        Supervisor::start(Memory::new(), &owner, one, one, stop.clone()).await?;
    let left = BoundModel::new(Arc::new(first), [1; 32]);
    let right = BoundModel::new(Arc::new(second), [2; 32]);
    let left_id = child("left")?;
    let right_id = child("right")?;
    let (_, output) = admit_behavior(&runtime, &owner, request("parent")?, move |_, _, scope| {
        let inputs = [left.reference().clone(), right.reference().clone()];
        let mut grant = scope.inference(CancellationToken::new(), move |input| {
            if input.model == *left.reference() {
                Ok((left_id.clone(), left.clone()))
            } else if input.model == *right.reference() {
                Ok((right_id.clone(), right.clone()))
            } else {
                Err(SupervisionError::Missing)
            }
        });
        Ok::<_, ()>(async move {
            for model in inputs {
                let (_, output) = grant
                    .infer(ModelRequest::new(model, messages()))
                    .await
                    .ok()?;
                assert_eq!(output.finish_reason, Some(FinishReason::Length));
            }
            Some(())
        })
    })
    .await?;
    tokio::time::timeout(Duration::from_secs(5), output.ok_or("missing result")?)
        .await??
        .ok_or("generation failed")?;
    stop.cancel();
    worker.await??;
    assert_eq!(left_calls.load(Ordering::SeqCst), 1);
    assert_eq!(right_calls.load(Ordering::SeqCst), 1);
    Ok(())
}
