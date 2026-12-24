//! Native stream projection tests.
use super::*;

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
