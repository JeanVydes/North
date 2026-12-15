#![doc = "Drive production Memory through the embeddable native supervisor."]
use norte_core::{
    ContinuityAdapter, FinishReason, GenerationCapabilities, Message, Model, ModelId, ModelRef,
    ModelRequest, ModelStream, ProviderId, StreamEvent, Usage, no_continuity::NoContinuity,
};
use north_runtime::{
    Cursor, ExecutionId, Fingerprint, Observation, Outcome, Owner, PrincipalId, RequestKey,
    ScopeId, Submission,
    supervisor::{BoundModel, ObservationReader, SupervisionError, Supervisor},
};
use north_store_memory::Memory;
use std::{
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

struct Provider {
    model: ModelRef,
    capabilities: GenerationCapabilities,
    calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl Model for Provider {
    fn reference(&self) -> &ModelRef {
        &self.model
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        &self.capabilities
    }
    fn continuity(&self) -> &dyn ContinuityAdapter {
        &NoContinuity
    }
    async fn stream(&self, request: ModelRequest) -> norte_core::Result<ModelStream> {
        assert_eq!(request.model, self.model);
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        if request.messages == [Message::user("fragmented")] {
            let stream = std::iter::once(StreamEvent::TextStart { index: 0 })
                .chain((0..256).map(|_| StreamEvent::TextDelta {
                    index: 0,
                    text: "a".into(),
                }))
                .chain(std::iter::once(StreamEvent::Finish(FinishReason::Stop)));
            return Ok(Box::pin(futures_util::stream::iter(stream.map(Ok))));
        }
        if index == 0 {
            assert_eq!(request.messages, messages());
        } else {
            assert_eq!(index, 1);
            assert_eq!(
                request.messages,
                vec![Message::user("follow up after length")]
            );
        }
        Ok(Box::pin(futures_util::stream::iter(
            events().into_iter().map(Ok),
        )))
    }
}

fn messages() -> Vec<Message> {
    vec![
        Message::user("prior request"),
        Message::assistant("prior reply"),
        Message::user("next request"),
    ]
}

fn events() -> [StreamEvent; 3] {
    let mut usage = Usage::default();
    usage.input_tokens = Some(13);
    usage.output_tokens = Some(7);
    [
        StreamEvent::TextStart { index: 0 },
        StreamEvent::Finish(FinishReason::Length),
        StreamEvent::Usage(usage),
    ]
}

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn request(id: &str) -> Check<Submission> {
    Ok(Submission::new(
        None,
        RequestKey::new("key")?,
        Fingerprint::new("exact")?,
        ExecutionId::new(id)?,
    ))
}

fn fixture() -> Check<(Owner, Provider, Arc<AtomicUsize>)> {
    let who = Owner::new(PrincipalId::new("consumer")?, ScopeId::new("local")?);
    let model = ModelRef::new(ProviderId::new("fixture")?, ModelId::new("native")?);
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = Provider {
        model,
        calls: Arc::clone(&calls),
        capabilities: GenerationCapabilities::default(),
    };
    Ok((who, provider, calls))
}

#[tokio::test]
async fn production_memory_runs_the_native_supervisor_without_redispatch() -> Check {
    let (who, provider, calls) = fixture()?;
    let generation = ModelRequest::new(provider.model.clone(), messages());
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let binding = BoundModel::new(Arc::new(provider), [1; 32]);
    let (runtime, worker) = Supervisor::start(Memory::new(), &who, cap, cap, stop.clone()).await?;

    let result = tokio::time::timeout(Duration::from_secs(5), async {
        let id = runtime
            .submit(
                &who,
                request("original")?,
                binding.clone(),
                generation.clone(),
            )
            .await?;
        assert_eq!(id, ExecutionId::new("original")?);
        assert_trace(&runtime.observations(), &who, &id).await?;
        assert_eq!(
            runtime
                .submit(&who, request("duplicate")?, binding.clone(), generation)
                .await?,
            id
        );
        Ok::<_, Box<dyn std::error::Error>>(id)
    })
    .await;
    stop.cancel();
    tokio::time::timeout(Duration::from_secs(5), worker).await???;
    let id = result??;
    // A late reader can audit settled work without holding the supervisor.
    let reader = runtime.observations();
    drop(runtime);
    tokio::time::timeout(Duration::from_secs(5), async {
        let outside = Owner::new(who.principal().clone(), ScopeId::new("other")?);
        assert!(matches!(
            reader.next(&outside, &id, Cursor::new(0)).await,
            Err(SupervisionError::Missing)
        ));
        assert_trace(&reader, &who, &id).await
    })
    .await??;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    Ok(())
}

// Same start, model, and finish reason as the one-call case. The consumer
// alone decides whether to submit one *new* request after settlement.
#[tokio::test]
async fn consumer_can_choose_one_follow_up_without_an_implicit_loop() -> Check {
    let (who, provider, calls) = fixture()?;
    let model = provider.model.clone();
    let stop = CancellationToken::new();
    // Observing a terminal does not imply the worker released its admission slot.
    let capacity = NonZeroUsize::new(2).ok_or("invalid fixture capacity")?;
    let binding = BoundModel::new(Arc::new(provider), [1; 32]);
    let (runtime, worker) = Supervisor::start(
        Memory::new(),
        &who,
        capacity,
        NonZeroUsize::MIN,
        stop.clone(),
    )
    .await?;
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        follow_up(&runtime, &who, model, &calls, &binding),
    )
    .await;
    stop.cancel();
    tokio::time::timeout(Duration::from_secs(5), worker).await???;
    result??;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    Ok(())
}

async fn follow_up(
    runtime: &Supervisor<Memory>,
    who: &Owner,
    model: ModelRef,
    calls: &AtomicUsize,
    binding: &BoundModel,
) -> Check {
    let reader = runtime.observations();
    let first = runtime
        .submit(
            who,
            request("original")?,
            binding.clone(),
            ModelRequest::new(model.clone(), messages()),
        )
        .await?;
    let finish = assert_trace(&reader, who, &first).await?;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    if finish == FinishReason::Length {
        let next = Submission::new(
            None,
            RequestKey::new("continuation")?,
            Fingerprint::new("follow-up-after-length")?,
            ExecutionId::new("second")?,
        );
        let generation = ModelRequest::new(model, vec![Message::user("follow up after length")]);
        let second = runtime
            .submit(who, next, binding.clone(), generation)
            .await?;
        assert_ne!(first, second);
        assert_eq!(
            assert_trace(&reader, who, &second).await?,
            FinishReason::Length
        );
    }
    Ok(())
}

async fn assert_trace(
    reader: &ObservationReader<Memory>,
    who: &Owner,
    id: &ExecutionId,
) -> Check<FinishReason> {
    let mut finish = None;
    let mut cursor = Cursor::new(0);
    for expected in [Observation::Started]
        .into_iter()
        .chain(events().map(|event| Observation::Inference(Box::new(event))))
        .chain([Observation::Terminal(Outcome::Completed)])
    {
        let (next, actual) = reader
            .next(who, id, cursor)
            .await?
            .ok_or("missing observation")?;
        assert!(next > cursor);
        assert_eq!(actual, expected);
        if let Observation::Inference(event) = actual
            && let StreamEvent::Finish(reason) = *event
        {
            finish = Some(reason);
        }
        cursor = next;
    }
    assert_eq!(reader.next(who, id, cursor).await?, None);
    finish.ok_or_else(|| "missing finish reason".into())
}

#[path = "supervision/behavior.rs"]
mod behavior;

#[path = "supervision/inference.rs"]
mod inference;
#[path = "supervision/retained_completion.rs"]
mod retained_completion;

#[path = "supervision/multimodel.rs"]
mod multimodel;

#[path = "supervision/quota.rs"]
mod quota;
