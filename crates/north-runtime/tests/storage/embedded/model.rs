//! Deterministic native SDK model for the supervisor integration tests.
use super::{Check, Memory};
use futures_util::{StreamExt, stream};
use norte_core::{
    ContinuityAdapter, FinishReason, GenerationCapabilities, Message, Model, ModelId, ModelRef,
    ModelRequest, ModelStream, ProviderId, StreamEvent, Usage, no_continuity::NoContinuity,
};
use north_runtime::{ExecutionId, Owner, State, Store};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::Notify;

#[derive(Default)]
pub(super) struct Control {
    pub(super) entered: Notify,
    pub(super) release: Notify,
    pub(super) calls: AtomicUsize,
}

pub(super) struct Probe {
    db: Memory,
    model: ModelRef,
    capabilities: GenerationCapabilities,
    pub(super) events: Vec<StreamEvent>,
    pub(super) tail: Option<Arc<Notify>>,
    owner: Owner,
    id: ExecutionId,
    pub(super) control: Arc<Control>,
}

#[async_trait::async_trait]
impl Model for Probe {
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
        // This callback is the external-effect boundary. Inspect the store
        // here rather than relying on the scheduling of the admission reply.
        assert!(
            matches!(self.db.snapshot(&self.owner, &self.id).await, Ok(s) if s.state() == State::Active)
        );
        self.control.calls.fetch_add(1, Ordering::SeqCst);
        self.control.entered.notify_one();
        self.control.release.notified().await;
        let mut events = self.events.clone().into_iter().map(Ok);
        if let Some(release) = self.tail.clone() {
            let first = events.next();
            let rest = stream::once(async move {
                release.notified().await;
                stream::iter(events)
            })
            .flatten();
            return Ok(Box::pin(stream::iter(first).chain(rest)));
        }
        Ok(Box::pin(stream::iter(events)))
    }
}

pub(super) fn events() -> [StreamEvent; 5] {
    let mut early = Usage::default();
    early.input_tokens = Some(11);
    early.audio_input_tokens = Some(1);
    [
        StreamEvent::TextStart { index: 0 },
        StreamEvent::TextDelta {
            index: 0,
            text: "sample output".into(),
        },
        StreamEvent::Usage(early),
        StreamEvent::Finish(FinishReason::Length),
        StreamEvent::Usage(final_usage()),
    ]
}

pub(super) fn final_usage() -> Usage {
    let mut usage = Usage::default();
    usage.input_tokens = Some(13);
    usage.output_tokens = Some(7);
    usage.reasoning_tokens = Some(2);
    usage.cache_read_tokens = Some(3);
    usage.cache_write_tokens = Some(0);
    usage
}

pub(super) fn model(name: &str) -> Check<ModelRef> {
    Ok(ModelRef::new(
        ProviderId::new("fixture")?,
        ModelId::new(name)?,
    ))
}

fn messages() -> Vec<Message> {
    vec![
        Message::user("prior request"),
        Message::assistant("prior reply"),
        Message::user("next request"),
    ]
}

pub(super) fn generation() -> Check<ModelRequest> {
    Ok(ModelRequest::new(model("native")?, messages()))
}

pub(super) fn probe(db: &Memory, owner: &Owner, id: &ExecutionId) -> Check<Probe> {
    Ok(Probe {
        model: model("native")?,
        capabilities: GenerationCapabilities::default(),
        db: db.clone(),
        events: events().into(),
        tail: None,
        owner: owner.clone(),
        id: id.clone(),
        control: Arc::new(Control::default()),
    })
}
