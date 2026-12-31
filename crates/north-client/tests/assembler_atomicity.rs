//! Regression tests proving failed `ToolCallDone` and `Closed` deliveries
//! leave `MessageAssembler` state and cursor unchanged across retries.

#[allow(dead_code, reason = "shared mock carrier helpers used across tests")]
#[path = "mock/carrier.rs"]
mod mock;

use mock::{Check, event_frame, msg_closed, msg_opened, new_attachment};
use north_client::{AssemblyError, DeliveryItem, MessageAssembler, NorthClient};
use north_domain::{
    Attachment, Event, ExecutionId, NorthMessageEvent, NorthMessageId, Observed, StreamEvent, Usage,
};
use std::num::NonZeroUsize;

fn nz(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap_or(NonZeroUsize::MIN)
}

fn usage_event(exec: &ExecutionId, input_tokens: u64) -> Event {
    let mut usage = Usage::default();
    usage.input_tokens = Some(input_tokens);
    Event::Usage(Observed {
        execution: exec.clone(),
        value: usage,
    })
}

async fn connect_scripted(
    binding: Attachment,
    events: Vec<(u64, Event)>,
) -> Check<(
    NorthClient<mock::MockCarrier, north_client::FixedClock>,
    Attachment,
)> {
    let carrier = mock::MockCarrier::new(mock::SharedSent::default())
        .with_handshake()?
        .with_responder(move |req| match &req.message {
            north_domain::Request::Attach(_) => {
                let mut frames = vec![mock::reply_frame(
                    &req.header.id,
                    north_domain::Response::Attached(binding.clone()),
                )];
                for (seq, event) in &events {
                    frames.push(event_frame(
                        &binding.session,
                        &binding.stream,
                        *seq,
                        None,
                        event.clone(),
                    ));
                }
                frames
            }
            _ => vec![],
        });
    let mut client = NorthClient::connect(
        carrier,
        north_client::ClientConfig::default(),
        north_client::FixedClock::new(1),
    )
    .await?;
    let attached = client
        .create_session(north_domain::NorthSessionTarget::Service)
        .await?;
    Ok((client, attached))
}

fn broken_tool_events(exec: &ExecutionId, mid: &NorthMessageId, tail: Event) -> Vec<(u64, Event)> {
    let call_id = north_domain::CallId::new();
    vec![
        (1, msg_opened(exec, mid)),
        (
            2,
            Event::Message(Observed {
                execution: exec.clone(),
                value: NorthMessageEvent::Stream(StreamEvent::ToolCallStart {
                    index: 0,
                    call_id,
                    name: "echo".to_owned(),
                }),
            }),
        ),
        (
            3,
            Event::Message(Observed {
                execution: exec.clone(),
                value: NorthMessageEvent::Stream(StreamEvent::ToolCallDelta {
                    index: 0,
                    call_id,
                    name: Some("echo".to_owned()),
                    arguments: "{broken".to_owned(),
                }),
            }),
        ),
        (4, usage_event(exec, 9)),
        (5, tail),
    ]
}

fn assert_atomic_retry(tail: Event) -> Check {
    let binding = new_attachment();
    let exec = ExecutionId::generate();
    let mid = NorthMessageId::generate();
    let events = broken_tool_events(&exec, &mid, tail);
    mock::block_on(async {
        let (mut client, attached) = connect_scripted(binding, events).await?;
        let mut assembler = MessageAssembler::new(&attached, nz(2), nz(4096));
        for seq in 1..=4 {
            let Some(DeliveryItem::Event(ev)) = client.next_delivery().await? else {
                return Err(format!("expected event {seq}").into());
            };
            assert_eq!(assembler.apply(&ev), Ok(None));
            client.confirm(ev.confirm)?;
        }
        let open_before = assembler.open_messages();
        let bytes_before = assembler.remaining_bytes();
        let usages_before = assembler.tracked_usages();
        let applied_before = assembler.applied_sequence();
        assert_eq!(open_before, 1);
        assert_eq!(usages_before, 1);
        assert_eq!(applied_before, 4);

        let Some(DeliveryItem::Event(terminal)) = client.next_delivery().await? else {
            return Err("expected failing event".into());
        };
        assert_eq!(assembler.apply(&terminal), Err(AssemblyError::Lifecycle));
        assert_eq!(assembler.open_messages(), open_before);
        assert_eq!(assembler.remaining_bytes(), bytes_before);
        assert_eq!(assembler.tracked_usages(), usages_before);
        assert_eq!(assembler.applied_sequence(), applied_before);
        // Retrying the exact same delivery fails identically instead of
        // silently dropping the tool call or advancing the cursor.
        assert_eq!(assembler.apply(&terminal), Err(AssemblyError::Lifecycle));
        assert_eq!(assembler.open_messages(), open_before);
        assert_eq!(assembler.remaining_bytes(), bytes_before);
        assert_eq!(assembler.tracked_usages(), usages_before);
        assert_eq!(assembler.applied_sequence(), applied_before);
        Ok(())
    })
}

#[test]
fn failed_message_close_is_transactional_and_preserves_state() -> Check {
    let exec = ExecutionId::generate();
    let mid = NorthMessageId::generate();
    assert_atomic_retry(msg_closed(&exec, &mid))
}

#[test]
fn failed_tool_call_done_preserves_state_and_rejects_retry() -> Check {
    let exec = ExecutionId::generate();
    assert_atomic_retry(Event::Message(Observed {
        execution: exec,
        value: NorthMessageEvent::Stream(StreamEvent::ToolCallDone { index: 0 }),
    }))
}
