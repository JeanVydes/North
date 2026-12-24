//! Regression oracles for the native-stream projection: every Norte
//! stream event is forwarded verbatim, usage goes to the usage event,
//! and settlement framing survives replay from any cursor position.

use super::*;
use norte_core::{
    CallId, Citation, CitationSource, ContinuityFragment, ContinuityScope, ContinuitySemantics,
    ContinuityToken, ExtensionPart, FinishReason, MediaKind, MediaMetadata, MimeType, Part,
    ProviderTool, ReasoningPart, ReasoningVisibility, TextPart, ToolResultPart, Usage, WireFamily,
};
use north_runtime::{
    Fingerprint, PrincipalId, RequestKey, ScopeId, Submission,
    supervisor::{BoundModel, Supervisor},
};
use north_store_memory::Memory;
use std::{num::NonZeroUsize, sync::atomic::Ordering, time::Duration};
use tokio_util::sync::CancellationToken;

#[path = "../supervision_parity/model.rs"]
mod model;

type Check<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn native(event: StreamEvent) -> Observation {
    Observation::Inference(Box::new(event))
}

fn ready() -> Position {
    Position {
        cursor: Cursor::new(1),
        progress: Progress::BeforeMessage,
        reasoning: BTreeMap::new(),
    }
}

fn opened() -> Position {
    Position {
        cursor: Cursor::new(2),
        progress: Progress::Opened,
        reasoning: BTreeMap::new(),
    }
}

#[test]
fn observation_replay_preserves_opening_and_native_text_events()
-> Result<(), Box<dyn std::error::Error>> {
    let id = ExecutionId::generate();
    let first = native(StreamEvent::TextDelta {
        index: 0,
        text: "é".into(),
    });
    let (opened, event) = ready()
        .project(&id, Cursor::new(2), first.clone())?
        .ok_or("missing opening")?;
    assert!(matches!(
        event,
        Event::Message(Observed {
            value: NorthMessageEvent::Opened(_),
            ..
        })
    ));
    let (added, part) = Position::decode(&opened)?
        .project(&id, Cursor::new(2), first.clone())?
        .ok_or("missing stream event")?;
    assert_eq!(
        Position::decode(&opened)?.project(&id, Cursor::new(2), first)?,
        Some((added.clone(), part.clone()))
    );
    let Event::Message(observed) = &part else {
        return Err("expected message event".into());
    };
    assert_eq!(
        observed.value,
        NorthMessageEvent::Stream(StreamEvent::TextDelta {
            index: 0,
            text: "é".into()
        })
    );
    let (_, event) = Position::decode(&added)?
        .project(
            &id,
            Cursor::new(3),
            native(StreamEvent::TextDelta {
                index: 0,
                text: "!".into(),
            }),
        )?
        .ok_or("missing delta")?;
    assert!(matches!(
        event,
        Event::Message(Observed {
            value: NorthMessageEvent::Stream(StreamEvent::TextDelta {
                index: 0,
                text,
            }),
            ..
        }) if text == "!"
    ));
    Ok(())
}

fn native_kinds(
    call: CallId,
    tool: &ProviderTool,
) -> Result<Vec<StreamEvent>, Box<dyn std::error::Error>> {
    Ok(vec![
        StreamEvent::TextStart { index: 0 },
        StreamEvent::ReasoningStart {
            index: 1,
            visibility: ReasoningVisibility::Full,
        },
        StreamEvent::ReasoningDelta {
            index: 1,
            text: "because".into(),
        },
        StreamEvent::RefusalDelta {
            index: 2,
            text: "no".into(),
        },
        StreamEvent::ToolCallStart {
            index: 3,
            call_id: call,
            name: "calc".into(),
        },
        StreamEvent::ToolCallDelta {
            index: 3,
            call_id: call,
            name: Some("calc".into()),
            arguments: "{}".into(),
        },
        StreamEvent::ToolCallDone { index: 3 },
        StreamEvent::MediaStart {
            index: 4,
            kind: MediaKind::Image,
            mime: MimeType::new("image/png")?,
            metadata: MediaMetadata::default(),
        },
        StreamEvent::MediaChunk {
            index: 4,
            bytes: vec![1, 2, 3],
            last: false,
        },
        StreamEvent::MediaMetadata {
            index: 4,
            metadata: MediaMetadata::default(),
        },
        StreamEvent::ProviderToolCall {
            index: 5,
            call_id: call,
            tool: tool.clone(),
            input: serde_json::Number::from(0).into(),
        },
        StreamEvent::ProviderToolResult {
            index: 6,
            call_id: call,
            tool: tool.clone(),
            output: serde_json::Number::from(0).into(),
            citations: vec![],
        },
        StreamEvent::Citation {
            index: 0,
            citation: Citation {
                source: CitationSource::Url("https://example.test".into()),
                title: None,
            },
        },
        StreamEvent::Part {
            index: 7,
            part: Part::Extension(ExtensionPart {
                namespace: "acme".into(),
                data: serde_json::Number::from(0).into(),
            }),
        },
        StreamEvent::Finish(FinishReason::ToolCalls),
    ])
}

#[test]
fn every_native_event_kind_is_forwarded_verbatim() -> Result<(), Box<dyn std::error::Error>> {
    let id = ExecutionId::generate();
    let call = CallId::new();
    let tool = ProviderTool {
        namespace: "acme".into(),
        name: "search".into(),
    };
    let events = native_kinds(call, &tool)?;
    let mut position = opened();
    for event in events {
        let (token, projected) = position
            .project(&id, Cursor::new(3), native(event.clone()))?
            .ok_or("missing projection")?;
        assert!(
            token.as_str().starts_with("3:open"),
            "{event:?} token {}",
            token.as_str()
        );
        assert_eq!(
            projected,
            visible(&id, NorthMessageEvent::Stream(event.clone())),
            "{event:?}"
        );
        position = Position::decode(&token)?;
    }
    Ok(())
}

#[test]
fn withheld_native_kinds_produce_no_frame() -> Result<(), Box<dyn std::error::Error>> {
    let id = ExecutionId::generate();
    let withheld = vec![
        StreamEvent::Continuity {
            index: 0,
            fragment: ContinuityFragment::new(
                WireFamily::new("test.wire")?,
                ContinuityScope::Any,
                1,
                ContinuitySemantics::Append,
                vec![9],
            ),
        },
        StreamEvent::ResponseMetadata {
            http_status: Some(200),
            retry_count: None,
            resolved_model: Some("model".into()),
            provider_request_id: None,
            provider_response_id: None,
            provider_conversation_id: None,
        },
        StreamEvent::Logprobs {
            index: 0,
            entries: vec![],
        },
        StreamEvent::SafetyRatings { ratings: vec![] },
    ];
    for event in withheld {
        let projected = opened().project(&id, Cursor::new(3), native(event.clone()))?;
        assert!(projected.is_none(), "{event:?} must be withheld");
    }
    Ok(())
}

#[test]
fn reasoning_visibility_gates_deltas_across_resume() -> Result<(), Box<dyn std::error::Error>> {
    let id = ExecutionId::generate();
    let mut position = opened();
    let redacted = position.project(
        &id,
        Cursor::new(3),
        native(StreamEvent::ReasoningStart {
            index: 1,
            visibility: ReasoningVisibility::Redacted,
        }),
    )?;
    assert!(redacted.is_none());
    let delta = position.project(
        &id,
        Cursor::new(4),
        native(StreamEvent::ReasoningDelta {
            index: 1,
            text: "hidden".into(),
        }),
    )?;
    assert!(delta.is_none());

    let (token, started) = opened()
        .project(
            &id,
            Cursor::new(3),
            native(StreamEvent::ReasoningStart {
                index: 1,
                visibility: ReasoningVisibility::Full,
            }),
        )?
        .ok_or("missing visible reasoning start")?;
    assert_eq!(token.as_str(), "3:open:r1F");
    assert!(matches!(
        started,
        Event::Message(Observed {
            value: NorthMessageEvent::Stream(StreamEvent::ReasoningStart { .. }),
            ..
        })
    ));
    let mut resumed = Position::decode(&token)?;
    let delta = resumed
        .project(
            &id,
            Cursor::new(4),
            native(StreamEvent::ReasoningDelta {
                index: 1,
                text: "shown".into(),
            }),
        )?
        .ok_or("missing visible reasoning delta")?;
    assert!(matches!(
        delta.1,
        Event::Message(Observed {
            value: NorthMessageEvent::Stream(StreamEvent::ReasoningDelta { text, .. }),
            ..
        }) if text == "shown"
    ));
    Ok(())
}

#[test]
fn whole_parts_are_sanitized_before_forwarding() -> Result<(), Box<dyn std::error::Error>> {
    let id = ExecutionId::generate();
    let token = ContinuityToken::new(
        WireFamily::new("test.wire")?,
        ContinuityScope::Any,
        1,
        vec![9],
    );
    let dirty = Part::Text(TextPart {
        text: "hi".into(),
        citations: vec![],
        continuity: Some(token),
    });
    let (forwarded_token, event) = opened()
        .project(
            &id,
            Cursor::new(3),
            native(StreamEvent::Part {
                index: 0,
                part: dirty,
            }),
        )?
        .ok_or("missing sanitized part")?;
    assert_eq!(forwarded_token.as_str(), "3:open");
    assert_eq!(
        event,
        visible(
            &id,
            NorthMessageEvent::Stream(StreamEvent::Part {
                index: 0,
                part: Part::Text(TextPart {
                    text: "hi".into(),
                    citations: vec![],
                    continuity: None,
                }),
            })
        )
    );
    let redacted = opened().project(
        &id,
        Cursor::new(3),
        native(StreamEvent::Part {
            index: 1,
            part: Part::Reasoning(norte_core::ReasoningPart {
                visibility: ReasoningVisibility::Redacted,
                text: String::new(),
                continuity: None,
            }),
        }),
    )?;
    assert!(redacted.is_none());
    Ok(())
}

#[test]
fn usage_is_published_on_the_usage_event_at_any_progress() -> Result<(), Box<dyn std::error::Error>>
{
    let id = ExecutionId::generate();
    let mut usage = Usage::default();
    usage.input_tokens = Some(11);
    for (mut position, marker) in [(ready(), "3:ready"), (opened(), "3:open")] {
        let (token, event) = position
            .project(
                &id,
                Cursor::new(3),
                native(StreamEvent::Usage(usage.clone())),
            )?
            .ok_or("missing usage")?;
        assert_eq!(token.as_str(), marker);
        assert!(matches!(
            event,
            Event::Usage(Observed { value, .. }) if value.input_tokens == Some(11)
        ));
    }
    Ok(())
}

#[test]
fn uncertain_settlement_is_not_a_retryable_failure() -> Result<(), RuntimeError> {
    let id = ExecutionId::generate();
    let terminal = Observation::Terminal(Outcome::Indeterminate);
    let (closed, event) = opened()
        .project(&id, Cursor::new(3), terminal.clone())?
        .ok_or(RuntimeError::InvalidIdentifier)?;
    assert!(matches!(
        event,
        Event::Message(Observed {
            value: NorthMessageEvent::Closed(_),
            ..
        })
    ));
    let (_, settlement) = Position::decode(&closed)?
        .project(&id, Cursor::new(3), terminal)?
        .ok_or(RuntimeError::InvalidIdentifier)?;
    assert!(matches!(
        settlement,
        Event::Execution(ExecutionObservationPayload {
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                outcome: ExecutionOutcome::Failed {
                    code: ErrorCode::Standard(StandardErrorCode::Indeterminate),
                    retryable: false,
                    ..
                }
            }),
            ..
        })
    ));
    Ok(())
}

#[tokio::test]
async fn native_stream_is_projected_without_loss() -> Check {
    tokio::time::timeout(Duration::from_secs(5), check_full_stream()).await?
}

async fn check_full_stream() -> Check {
    let (projection, id, control) = settled_projection().await?;
    let mut events = Vec::new();
    let mut after = None;
    loop {
        let (position, event) = projected(&projection, &id, after.as_ref()).await?;
        let settled = matches!(
            &event,
            Event::Execution(payload)
                if matches!(
                    payload.observation,
                    ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled { .. })
                )
        );
        if matches!(
            event,
            Event::Message(Observed {
                value: NorthMessageEvent::Closed(_),
                ..
            })
        ) {
            assert!(
                position.as_str().ends_with(":closed"),
                "{}",
                position.as_str()
            );
        }
        if settled {
            assert!(
                position.as_str().ends_with(":done"),
                "{}",
                position.as_str()
            );
        }
        events.push(event);
        after = Some(position);
        if settled {
            break;
        }
    }
    assert_eq!(events.len(), 10, "{events:?}");
    assert!(matches!(
        &events[2],
        Event::Message(Observed {
            value: NorthMessageEvent::Opened(_),
            ..
        })
    ));
    assert!(matches!(
        &events[3],
        Event::Message(Observed {
            value: NorthMessageEvent::Stream(StreamEvent::TextStart { index: 0 }),
            ..
        })
    ));
    assert!(matches!(&events[4],
        Event::Message(Observed {
            value: NorthMessageEvent::Stream(StreamEvent::TextDelta { index: 0, text })
            ,
            ..
        }) if text.as_str() == "sample output"
    ));
    assert!(matches!(&events[5],
        Event::Usage(Observed { value, .. }) if value.input_tokens == Some(11)
    ));
    assert!(matches!(
        &events[6],
        Event::Message(Observed {
            value: NorthMessageEvent::Stream(StreamEvent::Finish(FinishReason::Length)),
            ..
        })
    ));
    assert!(matches!(&events[7],
        Event::Usage(Observed { value, .. }) if value.input_tokens == Some(13)
    ));
    assert!(matches!(
        &events[8],
        Event::Message(Observed {
            value: NorthMessageEvent::Closed(_),
            ..
        })
    ));
    assert_eq!(
        events[9],
        lifecycle(
            &id,
            ExecutionLifecycle::Settled {
                outcome: ExecutionOutcome::Completed { stop_reason: None },
            },
        )
    );
    assert_eq!(projection.next(&id, after.as_ref()).await?, None);
    assert_eq!(control.calls.load(Ordering::SeqCst), 1);
    Ok(())
}

async fn projected(
    projection: &Observations<Memory>,
    id: &ExecutionId,
    after: Option<&ObservationCursor>,
) -> Check<(ObservationCursor, Event<NorthDomain>)> {
    projection
        .next(id, after)
        .await?
        .ok_or_else(|| "missing projected event".into())
}

async fn settled_projection() -> Check<(Observations<Memory>, ExecutionId, Arc<model::Control>)> {
    let probe = model::probe()?;
    let control = Arc::clone(&probe.control);
    let id = ExecutionId::generate();
    let execution = execution_id(&id)?;
    let request = Submission::new(
        None,
        RequestKey::new("cooperative-observation")?,
        Fingerprint::new("exact")?,
        execution.clone(),
    );
    let owner = Owner::new(PrincipalId::new("reader")?, ScopeId::new("cooperative")?);
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let (supervisor, worker) =
        Supervisor::start(Memory::new(), &owner, one, one, stop.clone()).await?;
    let admitted = supervisor
        .submit(
            &owner,
            request,
            BoundModel::new(Arc::new(probe), [1; 32]),
            model::generation()?,
        )
        .await?;
    assert_eq!(admitted, execution);
    control.entered.notified().await;
    control.release.notify_one();

    let reader = supervisor.observations();
    let mut after = Cursor::new(0);
    loop {
        let (next, item) = reader
            .next(&owner, &execution, after)
            .await?
            .ok_or("missing terminal")?;
        if let Observation::Terminal(outcome) = item {
            assert_eq!(outcome, Outcome::Completed);
            break;
        }
        after = next;
    }
    stop.cancel();
    worker.await??;
    Ok((
        Observations::new(owner, reader, Arc::new(OperationGate::default())),
        id,
        control,
    ))
}

#[test]
fn unknown_reasoning_delta_is_withheld() -> Result<(), Box<dyn std::error::Error>> {
    let id = ExecutionId::generate();
    let projected = opened().project(
        &id,
        Cursor::new(3),
        native(StreamEvent::ReasoningDelta {
            index: 7,
            text: "unknown visibility".into(),
        }),
    )?;
    assert!(projected.is_none());
    Ok(())
}

#[test]
fn nested_restricted_reasoning_is_withheld() -> Result<(), Box<dyn std::error::Error>> {
    let id = ExecutionId::generate();
    let nested = Part::ToolResult(ToolResultPart {
        call_id: CallId::new(),
        parts: vec![
            Part::Text(TextPart::new("visible")),
            Part::Reasoning(ReasoningPart {
                visibility: ReasoningVisibility::Redacted,
                text: "secret nested".into(),
                continuity: None,
            }),
        ],
        structured: None,
        is_error: false,
    });
    let (_, event) = opened()
        .project(
            &id,
            Cursor::new(3),
            native(StreamEvent::Part {
                index: 0,
                part: nested,
            }),
        )?
        .ok_or("missing sanitized tool result")?;
    let Event::Message(Observed {
        value: NorthMessageEvent::Stream(StreamEvent::Part { part, .. }),
        ..
    }) = event
    else {
        return Err("expected part event".into());
    };
    let Part::ToolResult(result) = part else {
        return Err("expected tool result".into());
    };
    assert_eq!(result.parts.len(), 1);
    assert!(matches!(
        result.parts.first(),
        Some(Part::Text(part)) if part.text == "visible"
    ));
    Ok(())
}
