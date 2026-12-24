//! Assembler oracle: native stream events of every kind fold through
//! Norte's own accumulator into exactly the parts the SDK produces.

use north_domain::{
    AttachMode, Attachment, AttachmentId, CallId, Domain, Envelope, Event, EventPosition,
    ExecutionId, FinishReason, Frame, FrameId, Message, NorthDomain, NorthMessageAssembler,
    NorthMessageEvent, NorthMessageId, Observed, Part, ReasoningVisibility, Role, Sequence,
    SessionId, StreamEvent, StreamId, StreamPosition,
};
use raep_client::{Correlated, Delivery, Processed};
use std::num::NonZeroUsize;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn sample_attachment() -> Attachment {
    Attachment {
        session: SessionId::generate(),
        stream: StreamId::generate(),
        mode: AttachMode::Controller,
        attachment: AttachmentId::generate(),
        high_water: None,
    }
}

fn processed(
    attachment: &Attachment,
    sequence: u64,
    execution: &ExecutionId,
    value: NorthMessageEvent,
) -> Check<Processed<NorthDomain>> {
    let sequence = Sequence::new(sequence).ok_or("sequence")?;
    Ok(Processed {
        frame: Frame::Event(Envelope::new(
            FrameId::generate(),
            1,
            EventPosition {
                session: attachment.session.clone(),
                position: StreamPosition {
                    stream: attachment.stream.clone(),
                    sequence,
                },
                request: None,
            },
            Event::Message(Observed {
                execution: execution.clone(),
                value,
            }),
        )),
        correlation: Correlated::Event,
        delivery: Delivery::Deliver {
            sequence: sequence.get(),
        },
        generation: 0,
    })
}

fn make_assembler(attachment: &Attachment) -> Check<NorthMessageAssembler> {
    Ok(NorthMessageAssembler::new(
        attachment,
        None,
        NonZeroUsize::MIN,
        NonZeroUsize::new(1_048_576).ok_or("bytes")?,
    ))
}

#[test]
fn every_native_part_kind_assembles_through_the_sdk_fold() -> Check {
    let attachment = sample_attachment();
    let execution = ExecutionId::generate();
    let message = NorthMessageId::generate();
    let call = CallId::new();
    let mut assembler = make_assembler(&attachment)?;
    let events = vec![
        NorthMessageEvent::Opened(message.clone()),
        NorthMessageEvent::Stream(StreamEvent::ReasoningDelta {
            index: 0,
            text: "because".into(),
        }),
        NorthMessageEvent::Stream(StreamEvent::TextDelta {
            index: 1,
            text: "hi".into(),
        }),
        NorthMessageEvent::Stream(StreamEvent::ToolCallStart {
            index: 2,
            call_id: call,
            name: "calc".into(),
        }),
        NorthMessageEvent::Stream(StreamEvent::ToolCallDelta {
            index: 2,
            call_id: call,
            name: None,
            arguments: "{}".into(),
        }),
        NorthMessageEvent::Stream(StreamEvent::ToolCallDone { index: 2 }),
        NorthMessageEvent::Stream(StreamEvent::RefusalDelta {
            index: 3,
            text: "no".into(),
        }),
        NorthMessageEvent::Stream(StreamEvent::Finish(FinishReason::ToolCalls)),
    ];
    for (index, value) in events.into_iter().enumerate() {
        let applied = assembler.apply(&processed(
            &attachment,
            index as u64 + 1,
            &execution,
            value,
        )?)?;
        assert!(applied.is_none());
    }
    let closed = assembler.apply(&processed(
        &attachment,
        9,
        &execution,
        NorthMessageEvent::Closed(message),
    )?)?;
    let observed = closed.ok_or("missing assembled message")?;
    assert_eq!(observed.execution, execution);
    let Message { role, parts, .. } = observed.value;
    assert_eq!(role, Role::Assistant);
    assert_eq!(parts.len(), 4, "{parts:?}");
    assert!(matches!(
        &parts[0],
        Part::Reasoning(part)
            if part.visibility == ReasoningVisibility::Full && part.text == "because"
    ));
    assert!(matches!(&parts[1], Part::Text(part) if part.text == "hi"));
    assert!(matches!(&parts[2], Part::ToolCall(part) if part.call_id == call));
    assert!(matches!(&parts[3], Part::Refusal(part) if part.text == "no"));
    Ok(())
}

#[test]
fn stream_events_without_opening_are_rejected() -> Check {
    let attachment = sample_attachment();
    let execution = ExecutionId::generate();
    let mut assembler = make_assembler(&attachment)?;
    let error = assembler
        .apply(&processed(
            &attachment,
            1,
            &execution,
            NorthMessageEvent::Stream(StreamEvent::TextDelta {
                index: 0,
                text: "hi".into(),
            }),
        )?)
        .err()
        .ok_or("expected lifecycle failure")?;
    assert_eq!(error, north_domain::NorthAssemblyError::Lifecycle);
    Ok(())
}

#[test]
fn domain_identity_is_stable() -> Check {
    let identity = NorthDomain::identity()?;
    assert_eq!(identity.name.as_str(), "north.domain");
    assert_eq!(identity.version.as_str(), "1");
    Ok(())
}
