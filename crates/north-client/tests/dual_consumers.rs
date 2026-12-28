//! Proof that two conceptually distinct consumers share `NorthClient` unchanged.

#[allow(dead_code, reason = "shared mock carrier helpers used across tests")]
#[path = "mock/carrier.rs"]
mod mock;

use mock::{
    Check, MockCarrier, SharedSent, event_frame, msg_closed, msg_delta, msg_opened, reply_frame,
};
use north_client::{
    Carrier, ClientClock, ClientConfig, DeliveryItem, ExecutionPhase, ExecutionTracker, FixedClock,
    MessageAssembler, NorthClient, SubmissionRequest, TrackerLimits,
};
use north_domain::{
    DomainExecutionObservation, Event, ExecutionAccepted, ExecutionId, ExecutionLifecycle,
    ExecutionObservationPayload, ExecutionOutcome, FinishReason, Message, NorthDomain,
    NorthMessageEvent, NorthMessageId, NorthSessionTarget, Observed, Request, Response,
    StreamEvent,
};
use std::num::NonZeroUsize;

struct LineCliConsumer {
    lines: Vec<String>,
}

impl LineCliConsumer {
    async fn run<C: Carrier<NorthDomain>, K: ClientClock>(
        client: &mut NorthClient<C, K>,
        prompt: &str,
    ) -> Check<Self> {
        let binding = client.create_session(NorthSessionTarget::Service).await?;
        let exec = client
            .submit(SubmissionRequest::new(Message::user(prompt)))
            .await?;
        let mut lines = vec![format!("session={} exec={exec}", binding.session)];
        while let Some(item) = client.next_delivery().await? {
            if let DeliveryItem::Event(ev) = item {
                match &ev.envelope.message {
                    Event::Message(obs) if obs.execution == exec => {
                        if let NorthMessageEvent::Stream(StreamEvent::TextDelta { text, .. }) =
                            &obs.value
                        {
                            lines.push(format!("out:{text}"));
                        }
                    }
                    Event::Execution(payload)
                        if payload.execution_id == exec && payload.observation.is_terminal() =>
                    {
                        lines.push("status:settled".to_owned());
                        client.confirm(ev.confirm)?;
                        break;
                    }
                    _ => {}
                }
                client.confirm(ev.confirm)?;
            }
        }
        Ok(Self { lines })
    }
}

struct ReactiveUiConsumer {
    status: String,
    transcript: Vec<String>,
    active_count: usize,
}

impl ReactiveUiConsumer {
    async fn run<C: Carrier<NorthDomain>, K: ClientClock>(
        client: &mut NorthClient<C, K>,
        prompt: &str,
    ) -> Check<Self> {
        let binding = client.create_session(NorthSessionTarget::Service).await?;
        let exec = client
            .submit(SubmissionRequest::new(Message::user(prompt)))
            .await?;
        let mut tracker = ExecutionTracker::new(TrackerLimits::default());
        tracker.record_accepted(exec.clone())?;
        let nz = |n| NonZeroUsize::new(n).unwrap_or(NonZeroUsize::MIN);
        let mut assembler = MessageAssembler::new(&binding, nz(4), nz(16_384));
        let mut transcript = Vec::new();
        while let Some(item) = client.next_delivery().await? {
            if let DeliveryItem::Event(ev) = item {
                tracker.apply_event(&ev.envelope.message)?;
                if let Some(done) = assembler.apply(&ev)? {
                    transcript.push(mock::join_text(&done.value.message));
                }
                let settled = tracker
                    .execution(&exec)
                    .is_some_and(|e| matches!(e.phase, ExecutionPhase::Settled(_)));
                client.confirm(ev.confirm)?;
                if settled {
                    break;
                }
            }
        }
        let status = match tracker.execution(&exec).map(|e| &e.phase) {
            Some(ExecutionPhase::Settled(ExecutionOutcome::Completed { .. })) => "complete",
            _ => "other",
        }
        .to_owned();
        Ok(Self {
            status,
            transcript,
            active_count: tracker.active_count(),
        })
    }
}

fn scripted_carrier(sent: SharedSent) -> Check<MockCarrier> {
    let binding = mock::new_attachment();
    let exec = ExecutionId::generate();
    let mid = NorthMessageId::generate();
    Ok(MockCarrier::new(sent)
        .with_handshake()?
        .with_responder(move |req| match &req.message {
            Request::Attach(_) => vec![reply_frame(
                &req.header.id,
                Response::Attached(binding.clone()),
            )],
            Request::Submit(_) => vec![
                reply_frame(
                    &req.header.id,
                    Response::Accepted(ExecutionAccepted {
                        execution: exec.clone(),
                    }),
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
                    msg_delta(&exec, "dual-"),
                ),
                event_frame(
                    &binding.session,
                    &binding.stream,
                    4,
                    None,
                    msg_delta(&exec, "ok"),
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
                    msg_closed(&exec, &mid),
                ),
                event_frame(
                    &binding.session,
                    &binding.stream,
                    7,
                    None,
                    Event::Execution(ExecutionObservationPayload {
                        execution_id: exec.clone(),
                        observation: DomainExecutionObservation::Lifecycle(
                            ExecutionLifecycle::Settled {
                                outcome: ExecutionOutcome::Completed { stop_reason: None },
                            },
                        ),
                    }),
                ),
            ],
            _ => vec![],
        }))
}

#[test]
fn cli_and_ui_consumers_share_identical_client_core() -> Check {
    mock::block_on(async {
        let mut c_cli = NorthClient::connect(
            scripted_carrier(SharedSent::default())?,
            ClientConfig::default(),
            FixedClock::new(10),
        )
        .await?;
        let cli = LineCliConsumer::run(&mut c_cli, "hi").await?;
        assert_eq!(
            cli.lines.get(1..),
            Some(
                [
                    "out:dual-".to_owned(),
                    "out:ok".to_owned(),
                    "status:settled".to_owned()
                ]
                .as_slice()
            )
        );
        let mut c_ui = NorthClient::connect(
            scripted_carrier(SharedSent::default())?,
            ClientConfig::default(),
            FixedClock::new(10),
        )
        .await?;
        let ui = ReactiveUiConsumer::run(&mut c_ui, "hi").await?;
        assert_eq!(ui.status, "complete");
        assert_eq!(ui.transcript, vec!["dual-ok".to_owned()]);
        assert_eq!(ui.active_count, 0);
        Ok(())
    })
}
