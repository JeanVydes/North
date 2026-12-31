//! Tests for presentation-agnostic `MessageAssembler` and `ExecutionTracker`.

#[allow(dead_code, reason = "shared mock carrier helpers used across tests")]
#[path = "mock/carrier.rs"]
mod mock;

use mock::{Check, event_frame, msg_closed, msg_delta, msg_opened, new_attachment};
use north_client::{
    AssemblyError, DeliveryItem, ExecutionPhase, ExecutionTracker, MessageAssembler, TrackerError,
    TrackerLimits,
};
use north_domain::{
    ActivitySet, Attachment, DomainExecutionObservation, Event, ExecutionId, ExecutionLifecycle,
    ExecutionObservationPayload, ExecutionOutcome, FinishReason, InteractionEvent, InteractionId,
    InteractionOpened, Message, NorthActivity, NorthInteractionRequest, NorthMessageEvent,
    NorthMessageId, Observed, StreamEvent, Usage,
};
use std::num::NonZeroUsize;

fn nz(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap_or(NonZeroUsize::MIN)
}

fn scripted_message_carrier(
    binding: Attachment,
    exec: ExecutionId,
    mid: NorthMessageId,
) -> Check<mock::MockCarrier> {
    Ok(mock::MockCarrier::new(mock::SharedSent::default())
        .with_handshake()?
        .with_responder(move |req| match &req.message {
            north_domain::Request::Attach(_) => vec![
                mock::reply_frame(
                    &req.header.id,
                    north_domain::Response::Attached(binding.clone()),
                ),
                event_frame(
                    &binding.session,
                    &binding.stream,
                    1,
                    None,
                    msg_opened(&exec, &mid),
                ),
                event_frame(
                    &binding.session,
                    &binding.stream,
                    2,
                    None,
                    Event::Message(Observed {
                        execution: exec.clone(),
                        value: NorthMessageEvent::Stream(StreamEvent::TextStart { index: 0 }),
                    }),
                ),
                event_frame(
                    &binding.session,
                    &binding.stream,
                    3,
                    None,
                    msg_delta(&exec, "hello "),
                ),
                event_frame(
                    &binding.session,
                    &binding.stream,
                    4,
                    None,
                    msg_delta(&exec, "client"),
                ),
                event_frame(
                    &binding.session,
                    &binding.stream,
                    5,
                    None,
                    Event::Message(Observed {
                        execution: exec.clone(),
                        value: NorthMessageEvent::Stream(StreamEvent::Finish(FinishReason::Stop)),
                    }),
                ),
                event_frame(
                    &binding.session,
                    &binding.stream,
                    6,
                    None,
                    Event::Usage(Observed {
                        execution: exec.clone(),
                        value: {
                            let mut usage = Usage::default();
                            usage.input_tokens = Some(12);
                            usage.output_tokens = Some(5);
                            usage
                        },
                    }),
                ),
                event_frame(
                    &binding.session,
                    &binding.stream,
                    7,
                    None,
                    msg_closed(&exec, &mid),
                ),
            ],
            _ => vec![],
        }))
}

#[test]
fn assembler_folds_messages_enforces_bounds_and_rejects_gaps() -> Check {
    let binding = new_attachment();
    let exec = ExecutionId::generate();
    let carrier = scripted_message_carrier(binding, exec.clone(), NorthMessageId::generate())?;
    mock::block_on(async {
        let mut client = north_client::NorthClient::connect(
            carrier,
            north_client::ClientConfig::default(),
            north_client::FixedClock::new(1),
        )
        .await?;
        let attached = client
            .create_session(north_domain::NorthSessionTarget::Service)
            .await?;
        let mut assembler = MessageAssembler::new(&attached, nz(1), nz(4096));
        let mut closed = None;
        for seq in 1..=7 {
            let Some(DeliveryItem::Event(ev)) = client.next_delivery().await? else {
                return Err(format!("expected event {seq}").into());
            };
            if let Some(obs) = assembler.apply(&ev)? {
                closed = Some(obs);
            }
            if seq == 1 {
                assert_eq!(assembler.apply(&ev), Err(AssemblyError::Gap));
            }
            client.confirm(ev.confirm)?;
        }
        let obs = closed.ok_or("expected assembled message")?;
        assert_eq!(obs.execution, exec);
        assert_eq!(obs.value.finish_reason, Some(FinishReason::Stop));
        assert_eq!(obs.value.usage.input_tokens, Some(12));
        assert_eq!(obs.value.usage.output_tokens, Some(5));
        assert_eq!(mock::join_text(&obs.value.message), "hello client");
        assert_eq!(assembler.open_messages(), 0);
        assert_eq!(assembler.remaining_bytes(), 4096);
        Ok(())
    })
}

#[test]
fn tracker_covers_phases_activities_interactions_and_eviction() -> Check {
    let mut tracker = ExecutionTracker::new(TrackerLimits {
        max_executions: nz(1),
        max_interactions: nz(1),
    });
    let e1 = ExecutionId::generate();
    let e2 = ExecutionId::generate();
    tracker.record_accepted(e1.clone())?;
    assert_eq!(tracker.active_count(), 1);
    assert!(matches!(
        tracker.record_accepted(e2.clone()),
        Err(TrackerError::Capacity(_))
    ));
    tracker.apply_event(&Event::Execution(ExecutionObservationPayload {
        execution_id: e1.clone(),
        observation: DomainExecutionObservation::Lifecycle(ExecutionLifecycle::Queued {
            position: Some(3),
        }),
    }))?;
    assert_eq!(
        tracker.execution(&e1).map(|e| &e.phase),
        Some(&ExecutionPhase::Queued { position: Some(3) })
    );
    let mut acts = ActivitySet::default();
    acts.active.push(NorthActivity::Generating);
    tracker.apply_event(&Event::Execution(ExecutionObservationPayload {
        execution_id: e1.clone(),
        observation: DomainExecutionObservation::Activities(acts),
    }))?;
    assert_eq!(
        tracker.execution(&e1).map(|e| e.activities.active.len()),
        Some(1)
    );
    let i1 = InteractionId::generate();
    let i2 = InteractionId::generate();
    let open = |id: &InteractionId| {
        Event::Interaction(Observed {
            execution: e1.clone(),
            value: InteractionEvent::Opened(InteractionOpened {
                id: id.clone(),
                request: NorthInteractionRequest::Approval(Message::user("ok?")),
                expires_at_ms: 999,
            }),
        })
    };
    tracker.apply_event(&open(&i1))?;
    assert!(matches!(
        tracker.apply_event(&open(&i2)),
        Err(TrackerError::Capacity(_))
    ));
    tracker.apply_event(&Event::Interaction(Observed {
        execution: e1.clone(),
        value: InteractionEvent::Resolved(i1),
    }))?;
    assert_eq!(tracker.pending_interactions().count(), 0);
    tracker.apply_event(&Event::Execution(ExecutionObservationPayload {
        execution_id: e1.clone(),
        observation: DomainExecutionObservation::Lifecycle(ExecutionLifecycle::Cancelling),
    }))?;
    assert_eq!(
        tracker.execution(&e1).map(|e| &e.phase),
        Some(&ExecutionPhase::Cancelling)
    );
    tracker.apply_event(&Event::Execution(ExecutionObservationPayload {
        execution_id: e1.clone(),
        observation: DomainExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
            outcome: ExecutionOutcome::Completed { stop_reason: None },
        }),
    }))?;
    assert_eq!(tracker.active_count(), 0);
    tracker.record_accepted(e2.clone())?;
    assert!(tracker.execution(&e1).is_none());
    assert!(tracker.execution(&e2).is_some());
    Ok(())
}
