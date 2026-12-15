//! A test consumer composes two native inferences using a typed, revocable
//! dependency. Neither the supervisor nor the provider chooses the second turn.
use super::capability::{Consumer, Grants, compose};
use super::*;
use norte_core::{
    ContinuityFragment, ContinuityScope, ContinuitySemantics, Part, ReplayDecision, Role,
    StreamAccumulator, WireFamily,
};
use norte_testing::{ScriptedModel, StrictContinuity};
use north_runtime::supervisor::behavior::Inference;

// Preserve access to the SDK's request trace without giving it to the consumer.
struct Trace(Arc<ScriptedModel>);

#[async_trait::async_trait]
impl Model for Trace {
    fn reference(&self) -> &ModelRef {
        self.0.reference()
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        self.0.capabilities()
    }
    fn continuity(&self) -> &dyn ContinuityAdapter {
        self.0.continuity()
    }
    async fn stream(&self, request: ModelRequest) -> norte_core::Result<ModelStream> {
        self.0.stream(request).await
    }
}

async fn read_answer(inference: &Inference<Memory>, adapter: &StrictContinuity) -> Option<Message> {
    let mut cursor = Cursor::new(0);
    let mut fold = StreamAccumulator::new(norte_core::StreamLimits::default());
    while let Some((next, event)) = inference.next(cursor).await.ok()? {
        cursor = next;
        if let Observation::Inference(native) = event {
            match *native {
                StreamEvent::Continuity { index, fragment } => {
                    fold.merge_continuity(index, fragment, adapter).ok()?;
                }
                event => {
                    fold.apply(event).ok()?;
                }
            }
        }
    }
    let answer = fold.finish().ok()?;
    (answer.finish_reason == Some(FinishReason::Stop))
        .then(|| Message::new(Role::Assistant, answer.parts))
}

async fn plan(
    child: &mut Inference<Memory>,
    consumer: Consumer,
    adapter: Arc<StrictContinuity>,
    binding: ModelRef,
    first: Submission,
    second: Submission,
) -> Option<Report> {
    let mut history = vec![Message::user("input")];
    let request = ModelRequest::new(binding.clone(), history.clone());
    if child.infer(first, request).await.ok()? != Outcome::Completed {
        return None;
    }
    let answer = read_answer(child, &adapter).await?;
    let report = consumer.evaluate(answer.text().parse().ok()?).ok()?;
    history.push(answer);
    history.push(Message::user(report.score.to_string()));
    let [_, message, _] = history.as_slice() else {
        return None;
    };
    let [Part::Text(text)] = message.parts.as_slice() else {
        return None;
    };
    if adapter.replay(&binding, &history, text.continuity.as_ref()?) != ReplayDecision::Replay {
        return None;
    }
    let next = ModelRequest::new(binding, history);
    (child.infer(second, next).await.ok()? == Outcome::Completed).then_some(report)
}

#[tokio::test]
async fn native_content_drives_authorized_follow_up() -> Check {
    tokio::time::timeout(Duration::from_secs(5), exercise()).await?
}

async fn exercise() -> Check {
    let (owner, provider, _) = fixture()?;
    let model = provider.model;
    let adapter = Arc::new(StrictContinuity::new(model.clone()));
    let fragment = ContinuityFragment::new(
        WireFamily::new("test.strict")?,
        ContinuityScope::Exact(model.clone()),
        1,
        ContinuitySemantics::Replace,
        b"opaque-proof".to_vec(),
    );
    let expected = adapter.merge(None, fragment.clone())?;
    let trace = Arc::new(
        ScriptedModel::new(model.clone())
            .with_continuity(adapter.clone())
            .turn(vec![
                StreamEvent::TextStart { index: 0 },
                StreamEvent::TextDelta {
                    index: 0,
                    text: "13".into(),
                },
                StreamEvent::Continuity { index: 0, fragment },
                StreamEvent::Finish(FinishReason::Stop),
            ])
            .turn_text("done"),
    );
    let stop = CancellationToken::new();
    let trace_model = Trace(trace.clone());
    let (runtime, worker) =
        Supervisor::start(Memory::new(), trace_model, &owner, ONE, ONE, stop.clone()).await?;
    let parent = ticket("delegated")?;
    let grants = Grants::granted();
    let consumer = compose(&grants)
        .ok_or("no B")?
        .bind(parent.execution().clone());
    let first = ticket("original")?;
    let second = ticket("derived")?;
    let id = admit(&runtime, &owner, parent, move |child| {
        Box::pin(plan(child, consumer, adapter, model, first, second))
    })
    .await?;
    let reader = runtime.observations();
    assert_eq!(terminal(&reader, &owner, &id).await?, Outcome::Completed);
    assert_eq!(
        result(&reader, &owner, &id).await?,
        Some(Report { score: 26 })
    );
    stop.cancel();
    worker.await??;
    assert_eq!(grants.calls(), 1);
    let requests = trace.requests();
    let [a, b] = requests.as_slice() else {
        return Err("expected exactly two calls".into());
    };
    assert_eq!(a.model, b.model);
    let [input, answer, derived] = b.messages.as_slice() else {
        return Err("bad history".into());
    };
    assert_eq!(a.messages, std::slice::from_ref(input));
    assert_eq!(answer.role, Role::Assistant);
    assert_eq!(answer.text(), "13");
    assert_eq!(derived, &Message::user("26"));
    let [Part::Text(text)] = answer.parts.as_slice() else {
        return Err("missing text".into());
    };
    assert_eq!(text.continuity.as_ref(), Some(&expected));
    let other = ModelRef::new(ProviderId::new("fixture")?, ModelId::new("other")?);
    assert_eq!(
        trace.continuity().replay(&other, &b.messages, &expected),
        ReplayDecision::Drop
    );
    Ok(())
}
