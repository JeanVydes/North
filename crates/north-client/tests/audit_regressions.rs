//! Regression tests for `North #106` audit findings B1–B5.

#[allow(dead_code, reason = "shared mock carrier helpers used across tests")]
#[path = "mock/carrier.rs"]
mod mock;

use mock::{Check, MockCarrier, SharedSent, event_frame, new_attachment, reply_frame};
use north_client::{
    ClientConfig, ClientCoreError, DeliveryItem, ExecutionPhase, ExecutionTracker, FixedClock,
    NorthClient, TrackerLimits, TypedInvocation,
};
use north_domain::{
    AttachAccess, ContractVersion, DomainExecutionObservation, ErrorCode, Event, ExecutionId,
    ExecutionLifecycle, ExecutionObservationPayload, ExecutionOutcome, ExtensionName,
    InteractionEvent, InteractionId, InteractionOpened, Message, NorthInteractionRequest,
    NorthMessageId, NorthSessionTarget, OperationContractId, ProtocolError, ReplayGap, Request,
    ResourceRef, Response, StandardErrorCode, StreamPosition,
};
use std::num::{NonZeroU64, NonZeroUsize};

fn opened(b: &north_domain::Attachment, seq: u64) -> north_domain::Frame {
    let (e, m) = (ExecutionId::generate(), NorthMessageId::generate());
    event_frame(&b.session, &b.stream, seq, None, mock::msg_opened(&e, &m))
}

fn empty_discovery(id: &north_domain::FrameId) -> north_domain::Frame {
    reply_frame(
        id,
        Response::Discovery(north_domain::DiscoveryResult {
            agents: vec![],
            operations: vec![],
        }),
    )
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Empty {}

#[test]
fn b1_attach_replay_unavailable_preserves_rejection_and_gap() -> Check {
    let binding = new_attachment();
    let gap = ReplayGap {
        stream: binding.stream.clone(),
        earliest: NonZeroU64::new(50),
        high_water: NonZeroU64::new(80),
    };
    let carrier = MockCarrier::new(SharedSent::default())
        .with_handshake()?
        .with_responder({
            let binding = binding.clone();
            let gap = gap.clone();
            move |req| match &req.message {
                Request::Attach(attach) if attach.after.is_some() => vec![reply_frame(
                    &req.header.id,
                    Response::Rejected(ProtocolError {
                        code: ErrorCode::Standard(StandardErrorCode::ReplayUnavailable),
                        message: "replay expired".to_owned(),
                        replay_gap: Some(gap.clone()),
                    }),
                )],
                Request::Attach(_) => vec![reply_frame(
                    &req.header.id,
                    Response::Attached(binding.clone()),
                )],
                _ => vec![],
            }
        });
    mock::block_on(async {
        let mut client =
            NorthClient::connect(carrier, ClientConfig::default(), FixedClock::new(10)).await?;
        let err = client
            .attach_session(
                binding.session,
                AttachAccess::Observe,
                Some(StreamPosition {
                    stream: binding.stream.clone(),
                    sequence: NonZeroU64::new(10).unwrap_or(NonZeroU64::MIN),
                }),
            )
            .await
            .err()
            .ok_or("expected replay rejection")?;
        match err {
            ClientCoreError::Rejected(rej) => {
                assert_eq!(
                    rej.standard_code(),
                    Some(StandardErrorCode::ReplayUnavailable)
                );
                assert_eq!(rej.replay_gap, Some(gap));
                Ok(())
            }
            other => Err(format!("expected Rejected(ReplayUnavailable), got {other:?}").into()),
        }
    })
}

#[test]
fn b2_detach_clears_stale_early_events_before_next_attach() -> Check {
    let b1 = new_attachment();
    let mut b2 = new_attachment();
    b2.mode = north_domain::AttachMode::Observer;
    let carrier = MockCarrier::new(SharedSent::default())
        .with_handshake()?
        .with_responder({
            let b1 = b1.clone();
            let b2 = b2.clone();
            move |req| match &req.message {
                Request::Attach(a) => {
                    let target = match &a.target {
                        north_domain::SessionTarget::Existing(sid) if *sid == b2.session => {
                            b2.clone()
                        }
                        _ => b1.clone(),
                    };
                    vec![reply_frame(&req.header.id, Response::Attached(target))]
                }
                Request::Detach(d) => vec![
                    opened(&b1, 1),
                    reply_frame(&req.header.id, Response::Detached(d.attachment.clone())),
                ],
                Request::Discover(_) => vec![opened(&b2, 1), empty_discovery(&req.header.id)],
                _ => vec![],
            }
        });
    mock::block_on(async {
        let mut client =
            NorthClient::connect(carrier, ClientConfig::default(), FixedClock::new(10)).await?;
        let _ = client.create_session(NorthSessionTarget::Service).await?;
        let _ = client.detach().await?;
        assert!(client.next_early_delivery().is_none());
        let _ = client
            .attach_session(b2.session.clone(), AttachAccess::Observe, None)
            .await?;
        let _ = client.discover().await?;
        let Some(DeliveryItem::Event(ev)) = client.next_delivery().await? else {
            return Err("expected session B event".into());
        };
        assert_eq!(ev.envelope.header.metadata.position.stream, b2.stream);
        client.confirm(ev.confirm)?;
        Ok(())
    })
}

#[test]
fn b3_out_of_order_confirm_returns_confirmation_order() -> Check {
    let binding = new_attachment();
    let carrier = MockCarrier::new(SharedSent::default())
        .with_handshake()?
        .with_responder({
            let binding = binding.clone();
            move |req| match &req.message {
                Request::Attach(_) => vec![reply_frame(
                    &req.header.id,
                    Response::Attached(binding.clone()),
                )],
                Request::Discover(_) => vec![
                    opened(&binding, 1),
                    opened(&binding, 2),
                    empty_discovery(&req.header.id),
                ],
                _ => vec![],
            }
        });
    mock::block_on(async {
        let mut client =
            NorthClient::connect(carrier, ClientConfig::default(), FixedClock::new(10)).await?;
        let _ = client.create_session(NorthSessionTarget::Service).await?;
        let _ = client.discover().await?;
        let Some(DeliveryItem::Event(ev1)) = client.next_delivery().await? else {
            return Err("expected ev1".into());
        };
        let Some(DeliveryItem::Event(ev2)) = client.next_delivery().await? else {
            return Err("expected ev2".into());
        };
        let err = client
            .confirm(ev2.confirm)
            .err()
            .ok_or("expected ConfirmationOrder")?;
        assert!(matches!(err, ClientCoreError::ConfirmationOrder));
        client.confirm(ev1.confirm)?;
        Ok(())
    })
}

#[test]
fn b4_invoke_typed_unexpected_response_returns_protocol_error() -> Check {
    let binding = new_attachment();
    let exec = ExecutionId::generate();
    let contract = OperationContractId {
        name: ExtensionName::new("example.op")?,
        version: ContractVersion::new("1")?,
    };
    let carrier = MockCarrier::new(SharedSent::default())
        .with_handshake()?
        .with_responder({
            let binding = binding.clone();
            move |req| match &req.message {
                Request::Attach(_) => vec![reply_frame(
                    &req.header.id,
                    Response::Attached(binding.clone()),
                )],
                Request::Invoke(_) => vec![reply_frame(
                    &req.header.id,
                    Response::Accepted(north_domain::ExecutionAccepted {
                        execution: exec.clone(),
                    }),
                )],
                _ => vec![],
            }
        });
    mock::block_on(async {
        let mut client =
            NorthClient::connect(carrier, ClientConfig::default(), FixedClock::new(10)).await?;
        let _ = client.create_session(NorthSessionTarget::Service).await?;
        let err = client
            .invoke_typed::<Empty, Empty>(TypedInvocation::new(
                contract,
                ResourceRef::Session(binding.session),
                Empty {},
            ))
            .await
            .err()
            .ok_or("expected Protocol error")?;
        assert!(matches!(
            err,
            ClientCoreError::Protocol(_)
                | ClientCoreError::Receive(raep_client::NextError::Client(
                    raep_client::ClientError::Protocol
                ))
        ));
        Ok(())
    })
}

#[test]
fn b5_tracker_settle_is_idempotent_and_prunes_orphaned_interactions() -> Check {
    let mut tracker = ExecutionTracker::new(TrackerLimits {
        max_executions: NonZeroUsize::new(8).unwrap_or(NonZeroUsize::MIN),
        max_interactions: NonZeroUsize::new(8).unwrap_or(NonZeroUsize::MIN),
    });
    let exec = ExecutionId::generate();
    let iid = InteractionId::generate();
    tracker.record_accepted(exec.clone())?;
    tracker.apply_event(&Event::Interaction(north_domain::Observed {
        execution: exec.clone(),
        value: InteractionEvent::Opened(InteractionOpened {
            id: iid,
            request: NorthInteractionRequest::Approval(Message::user("approve?")),
            expires_at_ms: 999,
        }),
    }))?;
    assert_eq!(tracker.pending_interactions().count(), 1);
    let completed = ExecutionOutcome::Completed { stop_reason: None };
    tracker.apply_event(&Event::Execution(ExecutionObservationPayload {
        execution_id: exec.clone(),
        observation: DomainExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
            outcome: completed.clone(),
        }),
    }))?;
    assert_eq!(tracker.pending_interactions().count(), 0);
    tracker.apply_event(&Event::Execution(ExecutionObservationPayload {
        execution_id: exec.clone(),
        observation: DomainExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
            outcome: ExecutionOutcome::Failed {
                code: ErrorCode::Standard(StandardErrorCode::BackendFailure),
                message: "late duplicate".to_owned(),
                retryable: false,
            },
        }),
    }))?;
    assert_eq!(
        tracker.execution(&exec).map(|e| &e.phase),
        Some(&ExecutionPhase::Settled(completed))
    );
    Ok(())
}
