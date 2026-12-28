//! Regression tests for `MessageAssembler` usage bounds, transactional close,
//! and snapshot-cursor recovery.

#[allow(dead_code, reason = "shared mock carrier helpers used across tests")]
#[path = "mock/carrier.rs"]
mod mock;

use mock::{Check, event_frame, msg_closed, msg_delta, msg_opened, new_attachment};
use north_client::{AssemblyError, DeliveryItem, MessageAssembler, NorthClient};
use north_domain::{
    Attachment, DomainExecutionObservation, Event, ExecutionId, ExecutionLifecycle,
    ExecutionObservationPayload, ExecutionOutcome, FinishReason, NorthMessageEvent, NorthMessageId,
    Observed, Sequence, StreamEvent, StreamId, StreamPosition, Usage,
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

fn settled_event(exec: &ExecutionId) -> Event {
    Event::Execution(ExecutionObservationPayload {
        execution_id: exec.clone(),
        observation: DomainExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
            outcome: ExecutionOutcome::Completed { stop_reason: None },
        }),
    })
}

async fn connect_scripted_at(
    binding: Attachment,
    events: Vec<(u64, Event)>,
    after: Option<StreamPosition>,
) -> Check<(
    NorthClient<mock::MockCarrier, north_client::FixedClock>,
    Attachment,
)> {
    let session = binding.session.clone();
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
    let attached = if let Some(cursor) = after {
        client
            .attach_session(
                session,
                north_domain::AttachAccess::AcquireController,
                Some(cursor),
            )
            .await?
    } else {
        client
            .create_session(north_domain::NorthSessionTarget::Service)
            .await?
    };
    Ok((client, attached))
}

async fn connect_scripted(
    binding: Attachment,
    events: Vec<(u64, Event)>,
) -> Check<(
    NorthClient<mock::MockCarrier, north_client::FixedClock>,
    Attachment,
)> {
    connect_scripted_at(binding, events, None).await
}

#[test]
fn usage_map_is_strictly_bounded_without_open_messages_or_terminals() -> Check {
    let e1 = ExecutionId::generate();
    let e2 = ExecutionId::generate();
    let e3 = ExecutionId::generate();
    mock::block_on(async {
        let cap_events = vec![
            (1, usage_event(&e1, 10)),
            (2, usage_event(&e2, 20)),
            (3, usage_event(&e1, 15)),
            (4, usage_event(&e3, 30)),
        ];
        let (mut c1, attached) = connect_scripted(new_attachment(), cap_events).await?;
        let mut assembler =
            MessageAssembler::new(&attached, nz(4), nz(4096)).with_max_usages(nz(2));
        for seq in 1..=3 {
            let Some(DeliveryItem::Event(ev)) = c1.next_delivery().await? else {
                return Err(format!("expected cap event {seq}").into());
            };
            assert_eq!(assembler.apply(&ev), Ok(None));
            c1.confirm(ev.confirm)?;
        }
        assert_eq!(assembler.tracked_usages(), 2);
        assert_eq!(assembler.applied_sequence(), 3);
        let Some(DeliveryItem::Event(d4_cap)) = c1.next_delivery().await? else {
            return Err("expected seq 4 usage".into());
        };
        assert_eq!(assembler.apply(&d4_cap), Err(AssemblyError::Capacity));
        assert_eq!(assembler.tracked_usages(), 2);
        assert_eq!(assembler.applied_sequence(), 3);

        // A terminal execution frees one slot so a new distinct usage succeeds.
        let release_events = vec![
            (1, usage_event(&e1, 10)),
            (2, usage_event(&e2, 20)),
            (3, settled_event(&e2)),
            (4, usage_event(&e3, 35)),
        ];
        let (mut c2, att2) = connect_scripted(new_attachment(), release_events).await?;
        let mut asm2 = MessageAssembler::new(&att2, nz(2), nz(4096));
        for seq in 1..=4 {
            let Some(DeliveryItem::Event(ev)) = c2.next_delivery().await? else {
                return Err(format!("expected release event {seq}").into());
            };
            assert_eq!(asm2.apply(&ev), Ok(None));
            c2.confirm(ev.confirm)?;
        }
        assert_eq!(asm2.tracked_usages(), 2);
        assert_eq!(asm2.applied_sequence(), 4);
        Ok(())
    })
}

#[test]
fn failed_message_close_is_transactional_and_preserves_state() -> Check {
    let binding = new_attachment();
    let exec = ExecutionId::generate();
    let mid = NorthMessageId::generate();
    let call_id = north_domain::CallId::new();
    let events = vec![
        (1, msg_opened(&exec, &mid)),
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
        (4, usage_event(&exec, 9)),
        (5, msg_closed(&exec, &mid)),
    ];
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

        let Some(DeliveryItem::Event(close_ev)) = client.next_delivery().await? else {
            return Err("expected close event".into());
        };
        assert_eq!(assembler.apply(&close_ev), Err(AssemblyError::Lifecycle));
        assert_eq!(assembler.open_messages(), open_before);
        assert_eq!(assembler.remaining_bytes(), bytes_before);
        assert_eq!(assembler.tracked_usages(), usages_before);
        assert_eq!(assembler.applied_sequence(), applied_before);
        // Retrying sees identical state instead of a silently dropped message.
        assert_eq!(assembler.apply(&close_ev), Err(AssemblyError::Lifecycle));
        assert_eq!(assembler.open_messages(), open_before);
        assert_eq!(assembler.remaining_bytes(), bytes_before);
        assert_eq!(assembler.tracked_usages(), usages_before);
        assert_eq!(assembler.applied_sequence(), applied_before);
        Ok(())
    })
}

#[test]
fn from_snapshot_position_resumes_at_cursor_and_rejects_mismatched_stream_or_gap() -> Check {
    let mut binding = new_attachment();
    binding.high_water = Sequence::new(45);
    let exec = ExecutionId::generate();
    let mid = NorthMessageId::generate();
    let wrong_pos = StreamPosition {
        stream: StreamId::generate(),
        sequence: Sequence::new(40).ok_or("seq 40")?,
    };
    assert!(matches!(
        MessageAssembler::from_snapshot_position(&binding, &wrong_pos, nz(2), nz(4096)),
        Err(AssemblyError::Stream)
    ));
    let events = vec![
        (40, msg_delta(&exec, "orphan")),
        (41, msg_opened(&exec, &mid)),
        (
            42,
            Event::Message(Observed {
                execution: exec.clone(),
                value: NorthMessageEvent::Stream(StreamEvent::TextStart { index: 0 }),
            }),
        ),
        (43, msg_delta(&exec, "resumed")),
        (
            44,
            Event::Message(Observed {
                execution: exec.clone(),
                value: NorthMessageEvent::Stream(StreamEvent::Finish(FinishReason::Stop)),
            }),
        ),
        (45, msg_closed(&exec, &mid)),
    ];
    mock::block_on(async {
        let snap39 = StreamPosition {
            stream: binding.stream.clone(),
            sequence: Sequence::new(39).ok_or("seq 39")?,
        };
        let (mut client, attached) =
            connect_scripted_at(binding, events, Some(snap39.clone())).await?;
        let mut mid_boundary =
            MessageAssembler::from_snapshot_position(&attached, &snap39, nz(2), nz(4096))?;
        let snap40 = StreamPosition {
            stream: attached.stream.clone(),
            sequence: Sequence::new(40).ok_or("seq 40")?,
        };
        let mut assembler =
            MessageAssembler::from_snapshot_position(&attached, &snap40, nz(2), nz(4096))?;
        assert_eq!(assembler.applied_sequence(), 40);

        let mut deliveries = Vec::new();
        for _ in 0..6 {
            let Some(DeliveryItem::Event(ev)) = client.next_delivery().await? else {
                return Err("expected event".into());
            };
            deliveries.push(ev);
        }
        let [d40, d41, d42, d43, d44, d45]: [_; 6] =
            deliveries.try_into().map_err(|_| "expected 6 events")?;
        // Orphaned mid-message Stream event at cursor+1 is rejected.
        assert_eq!(mid_boundary.apply(&d40), Err(AssemblyError::Lifecycle));
        assert_eq!(assembler.apply(&d40), Err(AssemblyError::Gap));
        assert_eq!(assembler.apply(&d42), Err(AssemblyError::Gap));
        for ev in [&d41, &d42, &d43, &d44] {
            assert_eq!(assembler.apply(ev), Ok(None));
        }
        let done = assembler.apply(&d45)?.ok_or("expected assembled message")?;
        assert_eq!(mock::join_text(&done.value.message), "resumed");
        assert_eq!(assembler.applied_sequence(), 45);
        assert_eq!(assembler.open_messages(), 0);
        Ok(())
    })
}
