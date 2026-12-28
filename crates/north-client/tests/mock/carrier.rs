//! Shared in-memory mock carrier for `north-client` contract tests.

use north_client::{ClientTransport, TransportFuture};
use north_domain::{
    AdvertisedCapability, Attachment, AttachmentId, CapabilitySet, ConnectionId, Control,
    Correlation, Domain, Envelope, Event, EventPosition, ExecutionId, Frame, FrameId, Hello,
    HelloLimits, NorthDomain, NorthMessageEvent, NorthMessageId, Observed, Request, Response,
    Sequence, SessionId, StreamId, StreamPosition, Welcome,
};
use raep_client::{CancelSafeRead, Carrier};
use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};

pub type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;
type Responder = Box<dyn FnMut(&Envelope<Request>) -> Vec<Frame> + Send>;

/// Minimal zero-dependency executor for synchronous mock-carrier futures.
pub fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => return output,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

/// Joins all text parts in a message without assuming a UI format.
pub fn join_text(message: &north_domain::Message) -> String {
    let mut out = String::new();
    for part in &message.parts {
        if let north_domain::Part::Text(text) = part {
            out.push_str(&text.text);
        }
    }
    out
}

#[derive(Debug, thiserror::Error)]
#[error("mock transport failure: {0}")]
pub struct MockTransportError(pub &'static str);

#[derive(Clone, Default)]
pub struct SharedSent(pub Arc<Mutex<Vec<Frame>>>);

impl SharedSent {
    pub fn drain(&self) -> Vec<Frame> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

pub struct MockCarrier {
    inbound: VecDeque<Result<Option<Frame>, MockTransportError>>,
    pub sent: SharedSent,
    responder: Option<Responder>,
    capabilities: CapabilitySet,
    pub shutdown_calls: usize,
}

impl MockCarrier {
    pub fn new(sent: SharedSent) -> Self {
        Self {
            inbound: VecDeque::new(),
            sent,
            responder: None,
            capabilities: CapabilitySet::new(),
            shutdown_calls: 0,
        }
    }

    pub fn with_handshake(self) -> Check<Self> {
        self.with_capabilities(Vec::new())
    }

    pub fn with_capabilities(mut self, advertised: Vec<AdvertisedCapability>) -> Check<Self> {
        let mut caps = CapabilitySet::new();
        for item in &advertised {
            match item {
                AdvertisedCapability::Known(known) => {
                    caps.insert(*known);
                }
                AdvertisedCapability::Extension(ext) => {
                    caps.insert_extension(ext.clone());
                }
                AdvertisedCapability::UnknownStandard(_) => {}
            }
        }
        self.capabilities = caps;
        let hello = Hello {
            domain: NorthDomain::identity()?,
            server_version: "test".to_owned(),
            capabilities: advertised,
            limits: HelloLimits {
                max_frame_bytes: 1_048_576,
                replay_buffer_events: 64,
            },
        };
        self.inbound.push_back(Ok(Some(Frame::Control(Envelope::new(
            FrameId::generate(),
            1,
            (),
            Control::Hello(hello),
        )))));
        Ok(self)
    }

    pub fn with_responder(
        mut self,
        f: impl FnMut(&Envelope<Request>) -> Vec<Frame> + Send + 'static,
    ) -> Self {
        self.responder = Some(Box::new(f));
        self
    }
}

pub fn welcome_frame(capabilities: CapabilitySet) -> Result<Frame, MockTransportError> {
    let domain = NorthDomain::identity().map_err(|_| MockTransportError("domain identity"))?;
    Ok(Frame::Control(Envelope::new(
        FrameId::generate(),
        2,
        (),
        Control::Welcome(Welcome {
            connection: ConnectionId::generate(),
            domain,
            capabilities,
        }),
    )))
}

pub fn reply_frame(req_id: &FrameId, response: Response) -> Frame {
    Frame::Response(Envelope::new(
        FrameId::generate(),
        3,
        Correlation {
            request: req_id.clone(),
        },
        response,
    ))
}

pub fn event_frame(
    session: &SessionId,
    stream: &StreamId,
    seq: u64,
    request: Option<FrameId>,
    event: Event,
) -> Frame {
    Frame::Event(Envelope::new(
        FrameId::generate(),
        4,
        EventPosition {
            session: session.clone(),
            position: StreamPosition {
                stream: stream.clone(),
                sequence: Sequence::new(seq).unwrap_or(Sequence::MIN),
            },
            request,
        },
        event,
    ))
}

pub fn new_attachment() -> Attachment {
    Attachment {
        session: SessionId::generate(),
        attachment: AttachmentId::generate(),
        stream: StreamId::generate(),
        mode: north_domain::AttachMode::Controller,
        high_water: None,
    }
}

pub fn msg_opened(execution: &ExecutionId, id: &NorthMessageId) -> Event {
    Event::Message(Observed {
        execution: execution.clone(),
        value: NorthMessageEvent::Opened(id.clone()),
    })
}

pub fn msg_delta(execution: &ExecutionId, text: &str) -> Event {
    Event::Message(Observed {
        execution: execution.clone(),
        value: NorthMessageEvent::Stream(north_domain::StreamEvent::TextDelta {
            index: 0,
            text: text.to_owned(),
        }),
    })
}

pub fn msg_closed(execution: &ExecutionId, id: &NorthMessageId) -> Event {
    Event::Message(Observed {
        execution: execution.clone(),
        value: NorthMessageEvent::Closed(id.clone()),
    })
}

impl Carrier<NorthDomain> for MockCarrier {
    type Error = MockTransportError;

    fn send(&mut self, frame: Frame) -> impl Future<Output = Result<(), Self::Error>> + Send {
        self.sent
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(frame.clone());
        let outcome = match frame {
            Frame::Control(env) => {
                if let Control::Negotiate(offer) = env.message {
                    let selected = self
                        .capabilities
                        .negotiate(&self.capabilities, &offer.capabilities);
                    match welcome_frame(selected) {
                        Ok(welcome) => {
                            self.inbound.push_front(Ok(Some(welcome)));
                            Ok(())
                        }
                        Err(err) => Err(err),
                    }
                } else {
                    Ok(())
                }
            }
            Frame::Request(req) => {
                if let Some(responder) = &mut self.responder {
                    for reply in responder(&req) {
                        self.inbound.push_back(Ok(Some(reply)));
                    }
                }
                Ok(())
            }
            Frame::Response(_) | Frame::Event(_) => Ok(()),
        };
        std::future::ready(outcome)
    }

    fn recv(&mut self) -> impl Future<Output = Result<Option<Frame>, Self::Error>> + Send {
        std::future::ready(self.inbound.pop_front().unwrap_or(Ok(None)))
    }

    fn shutdown(&mut self) -> impl Future<Output = Result<(), Self::Error>> + Send {
        self.shutdown_calls = self.shutdown_calls.saturating_add(1);
        std::future::ready(Ok(()))
    }
}

impl CancelSafeRead<NorthDomain> for MockCarrier {}

/// Scripted [`ClientTransport`] yielding queued mock carriers or open failures.
pub struct MockTransport {
    queue: Mutex<VecDeque<Result<MockCarrier, MockTransportError>>>,
}

impl MockTransport {
    pub fn from_results(items: Vec<Result<MockCarrier, MockTransportError>>) -> Self {
        Self {
            queue: Mutex::new(VecDeque::from(items)),
        }
    }
}

impl ClientTransport for MockTransport {
    type Carrier = MockCarrier;

    fn open(&self) -> TransportFuture<'_, Self::Carrier> {
        let next = self
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
            .unwrap_or(Err(MockTransportError("mock transport exhausted")));
        Box::pin(std::future::ready(next))
    }
}
