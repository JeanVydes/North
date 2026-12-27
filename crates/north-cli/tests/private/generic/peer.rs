//! Scripted RAEP peer for the generic CLI tests.

use crate::exchange::Error;
use north_domain::Domain;
use north_domain::NorthAgent;
use north_domain::NorthDomain;
use north_domain::{
    AgentDescriptor, AgentId, AttachAccess, AttachMode, Attachment, AttachmentId, CapabilitySet,
    ConnectionId, Control, Correlation, DiscoveryResult, Envelope, Event, EventPosition,
    ExecutionId, ExecutionLifecycle, ExecutionObservation, ExecutionObservationPayload,
    ExecutionOutcome, Frame, FrameId, Hello, HelloLimits, Idempotency, InvocationMode,
    InvocationOutcome, NorthSessionTarget, OperationContractId, OperationDescriptor, Request,
    ResourceKind, Response, Sequence, SessionId, SessionTarget, SideEffect, StreamId,
    StreamPosition, Welcome,
};
use raep_client::Carrier;
use std::{
    collections::VecDeque,
    future::ready,
    io,
    sync::{Arc, Mutex},
};
use tokio::time::Instant;

#[derive(Default)]
pub(super) struct Seen {
    log: Mutex<Vec<String>>,
}

impl Seen {
    pub(super) fn push(&self, text: &str) {
        if let Ok(mut log) = self.log.lock() {
            log.push(text.to_owned());
        }
    }

    pub(super) fn contains(&self, needle: &str) -> bool {
        self.log
            .lock()
            .is_ok_and(|log| log.iter().any(|entry| entry.contains(needle)))
    }
}

pub(super) struct Peer {
    frames: VecDeque<Frame>,
    seen: Arc<Seen>,
    pub(super) binding: Attachment,
    operations: Vec<OperationDescriptor>,
    async_execution: ExecutionId,
    pub(super) pending: VecDeque<Event>,
    sequence: u64,
}

impl Carrier<NorthDomain> for Peer {
    type Error = io::Error;

    fn send(&mut self, frame: Frame) -> impl Future<Output = io::Result<()>> + Send {
        match frame {
            Frame::Control(envelope) => match envelope.message {
                Control::Ack(_) => self.seen.push("ack"),
                _ => self.seen.push("control"),
            },
            Frame::Request(envelope) => {
                let id = envelope.header.id;
                match envelope.message {
                    Request::Discover(_) => {
                        self.seen.push("discover");
                        self.respond(
                            id,
                            Response::Discovery(DiscoveryResult {
                                agents: vec![AgentDescriptor {
                                    agent: NorthAgent {
                                        id: AgentId::generate(),
                                        name: "test".into(),
                                        description: None,
                                    },
                                    resources: vec![],
                                }],
                                operations: self.operations.clone(),
                            }),
                        );
                    }
                    Request::Attach(request) => match request.target {
                        SessionTarget::Create(NorthSessionTarget::Agent(_)) => {
                            self.seen.push("attach-create");
                            self.respond(id, Response::Attached(self.binding.clone()));
                        }
                        SessionTarget::Create(NorthSessionTarget::Service) => {
                            self.seen.push("attach-create-service");
                            self.respond(id, Response::Attached(self.binding.clone()));
                        }
                        SessionTarget::Create(_) => {
                            self.seen.push("unexpected-attach-target");
                            self.respond(id, Response::Attached(self.binding.clone()));
                        }
                        SessionTarget::Existing(session) => {
                            self.seen.push("attach-existing");
                            assert_eq!(session, self.binding.session);
                            assert_eq!(request.access, AttachAccess::Observe);
                            let mut binding = self.binding.clone();
                            binding.mode = request.access.mode();
                            self.respond(id, Response::Attached(binding));
                            self.release_events();
                        }
                        SessionTarget::ScopedCreate { .. } => self.seen.push("unexpected-attach"),
                    },
                    Request::Invoke(request) => {
                        self.seen.push("invoke");
                        if request.contract.name.as_str() == "test.async" {
                            // Events race the correlated response so the CLI
                            // must buffer them and acknowledge only after
                            // delivering them.
                            self.release_events();
                            self.respond(
                                id,
                                Response::Invoked(InvocationOutcome::Started(
                                    self.async_execution.clone(),
                                )),
                            );
                        } else {
                            self.respond(
                                id,
                                Response::Invoked(InvocationOutcome::Returned(request.input)),
                            );
                        }
                    }
                    Request::Submit(_) => {
                        self.seen.push("submit");
                        self.respond(
                            id,
                            Response::Accepted(north_domain::ExecutionAccepted {
                                execution: self.async_execution.clone(),
                            }),
                        );
                    }
                    Request::Cancel(request) => {
                        self.seen.push("cancel");
                        self.respond(id, Response::CancellationRequested(request.execution));
                    }
                    Request::Close(_) => {
                        self.seen.push("close");
                        self.respond(id, Response::Closed(self.binding.session.clone()));
                    }
                    _ => self.seen.push("unexpected"),
                }
            }
            _ => self.seen.push("unexpected-frame"),
        }
        ready(Ok(()))
    }

    fn recv(&mut self) -> impl Future<Output = io::Result<Option<Frame>>> + Send {
        ready(Ok(self.frames.pop_front()))
    }

    async fn shutdown(&mut self) -> io::Result<()> {
        tokio::task::yield_now().await;
        self.seen.push("shutdown");
        Ok(())
    }
}

impl Peer {
    fn respond(&mut self, request: FrameId, response: Response) {
        self.frames.push_back(
            Envelope::new(FrameId::generate(), 1, Correlation { request }, response).into(),
        );
    }

    fn release_events(&mut self) {
        while let Some(event) = self.pending.pop_front() {
            self.sequence = self.sequence.saturating_add(1);
            let sequence = Sequence::new(self.sequence).unwrap_or(Sequence::MIN);
            let metadata = EventPosition {
                session: self.binding.session.clone(),
                position: StreamPosition {
                    stream: self.binding.stream.clone(),
                    sequence,
                },
                request: None,
            };
            self.frames
                .push_back(Envelope::new(FrameId::generate(), 1, metadata, event).into());
        }
    }
}

pub(super) fn contract<E: std::error::Error + 'static>(
    name: &str,
) -> Result<OperationContractId, Error<E>> {
    Ok(OperationContractId {
        name: name.parse().map_err(|_| Error::Protocol)?,
        version: "1".parse().map_err(|_| Error::Protocol)?,
    })
}

fn descriptor<E: std::error::Error + 'static>(
    name: &str,
    mode: InvocationMode,
) -> Result<OperationDescriptor, Error<E>> {
    Ok(OperationDescriptor {
        id: contract(name)?,
        title: name.to_owned(),
        description: None,
        scope: north_domain::Scope::Extension(name.parse().map_err(|_| Error::Protocol)?),
        input_schema: true.into(),
        output_schema: true.into(),
        resources: vec![ResourceKind::Session],
        requires: CapabilitySet::new(),
        side_effect: SideEffect::Mutating,
        mode,
        idempotency: Idempotency::RequestId,
    })
}

pub(super) fn peer(
    async_execution: ExecutionId,
    pending: Vec<Event>,
) -> Result<(Peer, Arc<Seen>), Error<io::Error>> {
    let seen = Arc::new(Seen::default());
    let binding = Attachment {
        session: SessionId::generate(),
        stream: StreamId::generate(),
        mode: AttachMode::Controller,
        attachment: AttachmentId::generate(),
        high_water: None,
    };
    let control =
        |message: Control| Frame::Control(Envelope::new(FrameId::generate(), 1, (), message));
    let frames = VecDeque::from([
        control(Control::Hello(Hello {
            server_version: "test".into(),
            domain: NorthDomain::identity().unwrap(),
            capabilities: vec![],
            limits: HelloLimits {
                max_frame_bytes: 65_536,
                replay_buffer_events: 16,
            },
        })),
        control(Control::Welcome(Welcome {
            connection: ConnectionId::generate(),
            domain: NorthDomain::identity().unwrap(),
            capabilities: CapabilitySet::new(),
        })),
    ]);
    Ok((
        Peer {
            frames,
            seen: Arc::clone(&seen),
            binding,
            operations: vec![
                descriptor("test.echo", InvocationMode::Immediate)?,
                descriptor("test.async", InvocationMode::Asynchronous)?,
            ],
            async_execution,
            pending: pending.into(),
            sequence: 0,
        },
        seen,
    ))
}

pub(super) fn events(execution: &ExecutionId) -> Vec<Event> {
    vec![
        Event::Execution(ExecutionObservationPayload {
            execution_id: execution.clone(),
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Active),
        }),
        Event::Execution(ExecutionObservationPayload {
            execution_id: execution.clone(),
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                outcome: ExecutionOutcome::Completed { stop_reason: None },
            }),
        }),
        // An observation after the selected execution's terminal event still
        // belongs to the confirmed prefix and must be delivered before ACK.
        Event::Execution(ExecutionObservationPayload {
            execution_id: ExecutionId::generate(),
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Active),
        }),
    ]
}

pub(super) fn deadline() -> Instant {
    Instant::now()
        .checked_add(std::time::Duration::from_secs(5))
        .unwrap_or_else(Instant::now)
}
