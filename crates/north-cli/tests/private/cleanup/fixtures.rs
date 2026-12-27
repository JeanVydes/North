//! Inject carrier faults after a correlated response, not a second RAEP client.
use north_domain::Domain;
use north_domain::NorthDomain;
use north_domain::SessionTarget;
use north_domain::{
    AgentDescriptor, AgentId, AttachMode, Attachment, AttachmentId, CapabilitySet, ConnectionId,
    Control, Correlation, DiscoveryResult, Envelope, Event, EventPosition, ExecutionAccepted,
    ExecutionId, ExecutionLifecycle, ExecutionObservation, ExecutionObservationPayload,
    ExecutionOutcome, Frame, FrameId, Hello, HelloLimits, InvocationOutcome, NorthAgent,
    OperationDescriptor, Request, Response, Sequence, SessionId, StreamId, StreamPosition, Welcome,
};
use raep_client::Carrier;
use std::time::Duration;
use std::{
    collections::VecDeque,
    future::ready,
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::time::Instant;

#[derive(Clone, Copy)]
pub(crate) enum Fault {
    Ack,
    Close,
    CloseResponse,
    WrongClose,
    WrongAttach,
    Shutdown,
    Stall,
    MissingTerminal,
    Cancelled,
}

pub(crate) struct Peer {
    pub(super) fault: Fault,
    pub(super) frames: VecDeque<Frame>,
    pub(super) binding: Attachment,
    pub(super) operations: Vec<OperationDescriptor>,
    pub(super) calls: Arc<Attempts>,
}

#[derive(Default)]
pub(crate) struct Attempts {
    pub(super) ack: AtomicUsize,
    pub(super) close: AtomicUsize,
    pub(super) shutdown: AtomicUsize,
    pub(super) effect: AtomicUsize,
}

impl Attempts {
    pub(crate) fn snapshot(&self) -> [usize; 4] {
        [&self.ack, &self.close, &self.shutdown, &self.effect].map(|n| n.load(Ordering::Relaxed))
    }
}

pub(crate) fn deadline() -> Instant {
    Instant::now()
        .checked_add(Duration::from_secs(2))
        .unwrap_or_else(Instant::now)
}

pub(crate) fn peer(fault: Fault) -> Peer {
    let control = |message: Control| Envelope::new(FrameId::generate(), 1, (), message).into();
    Peer {
        fault,
        operations: vec![],
        calls: Arc::default(),
        frames: VecDeque::from([
            control(Control::Hello(Hello {
                server_version: "cleanup".into(),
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
        ]),
        binding: Attachment {
            session: SessionId::generate(),
            stream: StreamId::generate(),
            mode: AttachMode::Controller,
            attachment: AttachmentId::generate(),
            high_water: None,
        },
    }
}

impl Peer {
    fn respond(&mut self, request: FrameId, response: Response) {
        self.frames.push_back(
            Envelope::new(FrameId::generate(), 1, Correlation { request }, response).into(),
        );
    }

    fn submit(&mut self, request: FrameId) {
        let execution = ExecutionId::generate();
        self.respond(
            request,
            Response::Accepted(ExecutionAccepted {
                execution: execution.clone(),
            }),
        );
        let outcome = match self.fault {
            Fault::MissingTerminal => return,
            Fault::Cancelled => ExecutionOutcome::Cancelled,
            _ => ExecutionOutcome::Completed { stop_reason: None },
        };
        let metadata = EventPosition {
            session: self.binding.session.clone(),
            position: StreamPosition {
                stream: self.binding.stream.clone(),
                sequence: Sequence::MIN,
            },
            request: None,
        };
        let event = Event::Execution(ExecutionObservationPayload {
            execution_id: execution,
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled { outcome }),
        });
        self.frames
            .push_back(Envelope::new(FrameId::generate(), 1, metadata, event).into());
    }
}

impl Carrier<NorthDomain> for Peer {
    type Error = io::Error;

    fn send(&mut self, frame: Frame) -> impl Future<Output = io::Result<()>> + Send {
        if matches!(&frame, Frame::Control(c) if matches!(c.message, Control::Ack(_))) {
            self.calls.ack.fetch_add(1, Ordering::Relaxed);
            if matches!(self.fault, Fault::Ack) {
                return ready(Err(io::Error::other("lost ACK")));
            }
        }
        if let Frame::Request(envelope) = frame {
            let id = envelope.header.id;
            match envelope.message {
                Request::Discover(_) => self.respond(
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
                ),
                Request::Attach(request) => {
                    assert!(matches!(request.target, SessionTarget::Create(_)));
                    let id = if matches!(self.fault, Fault::WrongAttach) {
                        FrameId::generate()
                    } else {
                        id
                    };
                    self.respond(id, Response::Attached(self.binding.clone()));
                }
                Request::Submit(_) => {
                    self.calls.effect.fetch_add(1, Ordering::Relaxed);
                    self.submit(id);
                }
                Request::Invoke(req) => {
                    self.calls.effect.fetch_add(1, Ordering::Relaxed);
                    self.respond(
                        id,
                        Response::Invoked(InvocationOutcome::Returned(req.input)),
                    );
                }
                Request::Close(close) => {
                    self.calls.close.fetch_add(1, Ordering::Relaxed);
                    assert_eq!(close.attachment, self.binding.attachment);
                    if matches!(self.fault, Fault::Close | Fault::Cancelled) {
                        return ready(Err(io::Error::other("lost close")));
                    }
                    if !matches!(self.fault, Fault::CloseResponse) {
                        let session = if matches!(self.fault, Fault::WrongClose) {
                            SessionId::generate()
                        } else {
                            self.binding.session.clone()
                        };
                        self.respond(id, Response::Closed(session));
                    }
                }
                _ => return ready(Err(io::Error::other("unexpected request"))),
            }
        }
        ready(Ok(()))
    }

    fn recv(&mut self) -> impl Future<Output = io::Result<Option<Frame>>> + Send {
        if self.frames.is_empty() && matches!(self.fault, Fault::CloseResponse) {
            return ready(Err(io::Error::other("lost Close response")));
        }
        ready(Ok(self.frames.pop_front()))
    }

    async fn shutdown(&mut self) -> io::Result<()> {
        self.calls.shutdown.fetch_add(1, Ordering::Relaxed);
        match self.fault {
            Fault::Shutdown => Err(io::Error::other("private transport detail")),
            Fault::Stall => std::future::pending().await,
            _ => Ok(()),
        }
    }
}
