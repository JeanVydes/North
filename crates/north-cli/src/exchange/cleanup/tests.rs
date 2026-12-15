//! Inject carrier faults after a correlated response, not a second RAEP client.
use crate::{
    CommandKind,
    exchange::{Cleanup, Error, execute},
};
use raep_client::Carrier;
use raep_types::{
    AgentDescriptor, AgentId, AttachMode, Attachment, AttachmentId, CapabilitySet, ConnectionId,
    Control, Correlation, DiscoveryResult, Envelope, Event, EventPosition, ExecutionAccepted,
    ExecutionId, ExecutionLifecycle, ExecutionObservation, ExecutionObservationPayload,
    ExecutionOutcome, Frame, FrameId, Hello, HelloLimits, Idempotency, InvocationMode,
    InvocationOutcome, OperationContractId, OperationDescriptor, Request, ResourceKind, Response,
    Scope, Sequence, SessionId, SideEffect, StreamId, StreamPosition, Welcome,
};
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
enum Fault {
    Ack,
    Close,
    Shutdown,
    Stall,
    MissingTerminal,
    Cancelled,
}

struct Peer {
    fault: Fault,
    frames: VecDeque<Frame>,
    binding: Attachment,
    operations: Vec<OperationDescriptor>,
    calls: Arc<AtomicUsize>,
}

fn peer(fault: Fault) -> Peer {
    let control = |message: Control| Envelope::new(FrameId::generate(), 1, (), message).into();
    Peer {
        fault,
        operations: vec![],
        calls: Arc::default(),
        frames: VecDeque::from([
            control(Control::Hello(Hello {
                server_version: "cleanup".into(),
                capabilities: vec![],
                limits: HelloLimits {
                    max_frame_bytes: 65_536,
                    replay_buffer_events: 16,
                },
            })),
            control(Control::Welcome(Welcome {
                connection: ConnectionId::generate(),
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

impl Carrier for Peer {
    type Error = io::Error;

    fn send(&mut self, frame: Frame) -> impl Future<Output = io::Result<()>> + Send {
        if matches!(self.fault, Fault::Ack)
            && matches!(&frame, Frame::Control(c) if matches!(c.message,Control::Ack(_)))
        {
            return ready(Err(io::Error::other("lost ACK")));
        }
        if let Frame::Request(envelope) = frame {
            let id = envelope.header.id;
            match envelope.message {
                Request::Discover(_) => self.respond(
                    id,
                    Response::Discovery(DiscoveryResult {
                        agents: vec![AgentDescriptor {
                            id: AgentId::generate(),
                            name: "test".into(),
                            description: None,
                            resources: vec![],
                        }],
                        operations: self.operations.clone(),
                    }),
                ),
                Request::Attach(_) => self.respond(id, Response::Attached(self.binding.clone())),
                Request::Submit(_) => self.submit(id),
                Request::Invoke(req) => {
                    self.calls.fetch_add(1, Ordering::Relaxed);
                    self.respond(
                        id,
                        Response::Invoked(InvocationOutcome::Returned(req.input)),
                    );
                }
                Request::Close(_) if matches!(self.fault, Fault::Close | Fault::Cancelled) => {
                    return ready(Err(io::Error::other("lost close")));
                }
                Request::Close(_) => {
                    self.respond(id, Response::Closed(self.binding.session.clone()));
                }
                _ => return ready(Err(io::Error::other("unexpected request"))),
            }
        }
        ready(Ok(()))
    }

    fn recv(&mut self) -> impl Future<Output = io::Result<Option<Frame>>> + Send {
        ready(Ok(self.frames.pop_front()))
    }

    async fn shutdown(&mut self) -> io::Result<()> {
        match self.fault {
            Fault::Shutdown => Err(io::Error::other("private transport detail")),
            Fault::Stall => std::future::pending().await,
            _ => Ok(()),
        }
    }
}

#[tokio::test]
async fn cleanup_cannot_reverse_terminal_status() -> Result<(), Error<io::Error>> {
    for fault in [
        Fault::Ack,
        Fault::Close,
        Fault::Cancelled,
        Fault::MissingTerminal,
    ] {
        let exchange = execute(
            peer(fault),
            CommandKind::Prompt("task".into()),
            &mut Vec::new(),
        )
        .await?;
        let outcome = exchange.finish(Instant::now()).await;
        match fault {
            Fault::Cancelled => assert!(matches!(outcome, Err(Error::Cancelled))),
            Fault::MissingTerminal => assert!(matches!(outcome, Err(Error::Interrupted))),
            _ => assert!(matches!(outcome, Ok(Cleanup::Incomplete))),
        }
    }
    Ok(())
}

#[tokio::test]
async fn flushed_output_survives_shutdown_failure_or_deadline() -> Result<(), Error<io::Error>> {
    for fault in [Fault::Shutdown, Fault::Stall] {
        let mut output = Vec::new();
        let exchange = execute(peer(fault), CommandKind::Discover, &mut output).await?;
        assert_eq!(output.last(), Some(&b'\n'));
        assert!(matches!(
            exchange.finish(Instant::now()).await?,
            Cleanup::Incomplete
        ));
    }
    Ok(())
}

#[tokio::test]
async fn close_failure_does_not_replay_or_invalidate_invoke()
-> Result<(), Box<dyn std::error::Error>> {
    let mut carrier = peer(Fault::Close);
    let calls = carrier.calls.clone();
    let id = OperationContractId {
        name: "test.echo".parse()?,
        version: "1".parse()?,
    };
    carrier.operations.push(OperationDescriptor {
        id: id.clone(),
        title: "Return input".into(),
        description: None,
        scope: Scope::Extension(id.name.clone()),
        input_schema: true.into(),
        output_schema: true.into(),
        resources: vec![ResourceKind::Session],
        requires: CapabilitySet::new(),
        side_effect: SideEffect::Mutating,
        mode: InvocationMode::Immediate,
        idempotency: Idempotency::None,
    });
    let mut output = Vec::new();
    let command = CommandKind::Invoke(Box::new(id), "42".into());
    let exchange = execute(carrier, command, &mut output).await?;
    assert_eq!(output, b"42\n");
    assert!(matches!(
        exchange.finish(Instant::now()).await?,
        Cleanup::Incomplete
    ));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    Ok(())
}
