//! Assembler oracle: native stream events of every kind fold through
//! Norte's own accumulator into exactly the parts the SDK produces.

use super::{NorthAssemblyError, NorthMessageAssembler};
use north_domain::{
    AttachMode, Attachment, AttachmentId, CallId, Envelope, Event, EventPosition, ExecutionId,
    FinishReason, Frame, FrameId, Message, NorthDomain, NorthMessageEvent, NorthMessageId,
    Observed, Part, ReasoningVisibility, Role, Sequence, SessionId, StreamEvent, StreamId,
    StreamPosition, Usage,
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
    assert_eq!(observed.value.finish_reason, Some(FinishReason::ToolCalls));
    let Message { role, parts, .. } = observed.value.message;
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
    assert_eq!(error, NorthAssemblyError::Lifecycle);
    Ok(())
}

fn processed_usage(
    attachment: &Attachment,
    sequence: u64,
    execution: &ExecutionId,
    usage: Usage,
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
            Event::Usage(Observed {
                execution: execution.clone(),
                value: usage,
            }),
        )),
        correlation: Correlated::Event,
        delivery: Delivery::Deliver {
            sequence: sequence.get(),
        },
        generation: 0,
    })
}

#[test]
fn rejected_close_preserves_the_open_message() -> Check {
    let attachment = sample_attachment();
    let execution = ExecutionId::generate();
    let other = ExecutionId::generate();
    let message = NorthMessageId::generate();
    let mut assembler = make_assembler(&attachment)?;
    assembler.apply(&processed(
        &attachment,
        1,
        &execution,
        NorthMessageEvent::Opened(message.clone()),
    )?)?;
    assembler.apply(&processed(
        &attachment,
        2,
        &execution,
        NorthMessageEvent::Stream(StreamEvent::TextDelta {
            index: 0,
            text: "hi".into(),
        }),
    )?)?;
    // A close correlated to another execution is rejected and must not
    // destroy the open accumulator (sequence 3 is consumed by the
    // rejected frame; the stream itself records the rejection).
    let rejected = assembler.apply(&processed(
        &attachment,
        3,
        &other,
        NorthMessageEvent::Closed(message.clone()),
    )?);
    assert!(matches!(rejected, Err(NorthAssemblyError::Lifecycle)));
    let result = assembler.apply(&processed(
        &attachment,
        3,
        &execution,
        NorthMessageEvent::Closed(message),
    )?)?;
    let observed = result.ok_or("missing assembled message")?;
    assert!(matches!(
        &observed.value.message.parts[..],
        [Part::Text(part)] if part.text == "hi"
    ));
    Ok(())
}

#[test]
fn second_open_for_same_execution_is_rejected() -> Check {
    let attachment = sample_attachment();
    let execution = ExecutionId::generate();
    let mut assembler = make_assembler(&attachment)?;
    assembler.apply(&processed(
        &attachment,
        1,
        &execution,
        NorthMessageEvent::Opened(NorthMessageId::generate()),
    )?)?;
    let rejected = assembler.apply(&processed(
        &attachment,
        2,
        &execution,
        NorthMessageEvent::Opened(NorthMessageId::generate()),
    )?);
    assert!(matches!(rejected, Err(NorthAssemblyError::Lifecycle)));
    Ok(())
}

#[test]
fn usage_events_are_carried_into_the_assembled_message() -> Check {
    let attachment = sample_attachment();
    let execution = ExecutionId::generate();
    let message = NorthMessageId::generate();
    let mut assembler = make_assembler(&attachment)?;
    assembler.apply(&processed(
        &attachment,
        1,
        &execution,
        NorthMessageEvent::Opened(message.clone()),
    )?)?;
    let mut usage = Usage::default();
    usage.input_tokens = Some(7);
    usage.output_tokens = Some(3);
    assembler.apply(&processed_usage(&attachment, 2, &execution, usage)?)?;
    let result = assembler.apply(&processed(
        &attachment,
        3,
        &execution,
        NorthMessageEvent::Closed(message),
    )?)?;
    let observed = result.ok_or("missing assembled message")?;
    assert_eq!(observed.value.usage.input_tokens, Some(7));
    assert_eq!(observed.value.usage.output_tokens, Some(3));
    assert_eq!(observed.value.finish_reason, None);
    Ok(())
}
