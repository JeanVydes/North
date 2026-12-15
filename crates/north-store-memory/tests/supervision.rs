#![doc = "Drive production Memory through the embeddable native supervisor."]
use norte_core::{
    ContinuityAdapter, FinishReason, GenerationCapabilities, Message, Model, ModelId, ModelRef,
    ModelRequest, ModelStream, ProviderId, StreamEvent, Usage, no_continuity::NoContinuity,
};
use north_runtime::{
    Cursor, ExecutionId, Fingerprint, Observation, Outcome, Owner, PrincipalId, RequestKey,
    ScopeId, Submission,
    supervisor::{ObservationReader, SupervisionError, Supervisor},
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
        assert_eq!(request.messages, messages());
        self.calls.fetch_add(1, Ordering::SeqCst);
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

#[tokio::test]
async fn production_memory_runs_the_native_supervisor_without_redispatch() -> Check {
    let who = Owner::new(PrincipalId::new("consumer")?, ScopeId::new("local")?);
    let model = ModelRef::new(ProviderId::new("fixture")?, ModelId::new("native")?);
    let generation = ModelRequest::new(model.clone(), messages());
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = Provider {
        model,
        calls: Arc::clone(&calls),
        capabilities: GenerationCapabilities::default(),
    };
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let (runtime, worker) =
        Supervisor::start(Memory::new(), provider, &who, cap, cap, stop.clone()).await?;

    let result = tokio::time::timeout(Duration::from_secs(5), async {
        let id = runtime
            .submit(&who, request("original")?, generation.clone())
            .await?;
        assert_eq!(id, ExecutionId::new("original")?);
        assert_trace(&runtime.observations(), &who, &id).await?;
        assert_eq!(
            runtime
                .submit(&who, request("duplicate")?, generation)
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

async fn assert_trace(reader: &ObservationReader<Memory>, who: &Owner, id: &ExecutionId) -> Check {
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
        cursor = next;
    }
    assert_eq!(reader.next(who, id, cursor).await?, None);
    Ok(())
}
