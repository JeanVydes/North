//! RAEP 3.0 §11: exercise the official client at its typed carrier boundary.
//! No network or database: the peer scripts delivery, not application progress.

use north_domain::Domain;
use north_domain::NorthDomain;
use north_domain::{
    AttachAccess, AttachMode, AttachRequest, Attachment, AttachmentId, CapabilitySet, ClientId,
    ConnectionId, Control, Correlation, DeliveryInterrupted, Envelope, Event, EventPosition,
    ExecutionId, ExecutionLifecycle, ExecutionObservation, ExecutionObservationPayload, Frame,
    FrameId, Hello, HelloLimits, InvocationId, Negotiate, ProtocolError, ReplayGap, Request,
    Response, Sequence, SessionId, SessionTarget, StreamId, StreamPosition, Welcome,
};
use raep_client::{Carrier, Client, ClientError, Delivery};
use std::{collections::VecDeque, error::Error, io};
use tokio::sync::mpsc::{self, Receiver, Sender};

struct Peer {
    incoming: VecDeque<Frame>,
    sent: Sender<Frame>,
}

impl Carrier<NorthDomain> for Peer {
    type Error = io::Error;
    fn send(&mut self, frame: Frame) -> impl Future<Output = io::Result<()>> + Send {
        std::future::ready(
            self.sent
                .try_send(frame)
                .map_err(|_| io::Error::other("unexpected extra frame")),
        )
    }
    fn recv(&mut self) -> impl Future<Output = io::Result<Option<Frame>>> + Send {
        std::future::ready(Ok(self.incoming.pop_front()))
    }
}

fn control(body: Control) -> Frame {
    Envelope::new(FrameId::generate(), 1, (), body).into()
}

fn peer() -> Result<(Peer, Receiver<Frame>), Box<dyn Error>> {
    let (sent, received) = mpsc::channel(4);
    let incoming = VecDeque::from([
        control(Control::Hello(Hello {
            server_version: "boundary".into(),
            domain: NorthDomain::identity()?,
            capabilities: vec![],
            limits: HelloLimits {
                max_frame_bytes: 65_536,
                replay_buffer_events: 16,
            },
        })),
        control(Control::Welcome(Welcome {
            connection: ConnectionId::generate(),
            domain: NorthDomain::identity()?,
            capabilities: CapabilitySet::new(),
        })),
    ]);
    Ok((Peer { incoming, sent }, received))
}

fn observe(session: SessionId) -> AttachRequest {
    AttachRequest {
        target: SessionTarget::Existing(session),
        access: AttachAccess::Observe,
        invocation: InvocationId::generate(),
        after: None,
    }
}

fn feed(peer: &mut Peer, binding: &Attachment) {
    for number in 1..=8 {
        let position = StreamPosition {
            stream: binding.stream.clone(),
            sequence: Sequence::new(number).unwrap_or(Sequence::MIN),
        };
        let metadata = EventPosition {
            session: binding.session.clone(),
            position,
            request: None,
        };
        let event = Event::Execution(ExecutionObservationPayload {
            execution_id: ExecutionId::generate(),
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Admitted),
        });
        peer.incoming
            .push_back(Envelope::new(FrameId::generate(), 1, metadata, event).into());
    }
    peer.incoming
        .push_back(control(Control::DeliveryInterrupted(DeliveryInterrupted {
            attachment: binding.attachment.clone(),
            error: ProtocolError::replay_unavailable(
                "tail evicted",
                ReplayGap {
                    stream: binding.stream.clone(),
                    earliest: Sequence::new(10),
                    high_water: Sequence::new(12),
                },
            ),
        })));
}

async fn connected(
    binding: &Attachment,
) -> Result<(Client<NorthDomain, Peer>, Receiver<Frame>), Box<dyn Error>> {
    let (mut original, mut sent) = peer()?;
    let request = FrameId::generate();
    let correlation = Correlation {
        request: request.clone(),
    };
    original.incoming.push_back(
        Envelope::new(
            FrameId::generate(),
            1,
            correlation,
            Response::Attached(binding.clone()),
        )
        .into(),
    );
    feed(&mut original, binding);
    let offer = Negotiate {
        client: ClientId::generate(),
        domain: NorthDomain::identity()?,
        capabilities: vec![],
    };
    let mut client = Client::connect(original, offer, 16).await?;
    client
        .send(Envelope::new(
            request,
            1,
            (),
            Request::Attach(observe(binding.session.clone())),
        ))
        .await?;
    assert!(matches!(sent.try_recv()?, Frame::Control(_)));
    assert!(matches!(sent.try_recv()?, Frame::Request(_)));
    client.receive().await?.ok_or("missing attach response")?;
    assert_eq!(client.attachment(), Some(binding));
    Ok((client, sent))
}

async fn check_resume(
    client: &mut Client<NorthDomain, Peer>,
    binding: &Attachment,
) -> Result<(), Box<dyn Error>> {
    let (replacement, mut sent) = peer()?;
    client
        .reconnect(replacement, observe(binding.session.clone()), 5)
        .await?;
    assert!(matches!(sent.try_recv()?, Frame::Control(_)));
    let Frame::Request(Envelope {
        message: Request::Attach(attach),
        ..
    }) = sent.try_recv()?
    else {
        return Err("missing resume request".into());
    };
    let position = attach.after.ok_or("missing resume cursor")?;
    assert_eq!(position.stream, binding.stream);
    assert_eq!(position.sequence.get(), 6);
    assert!(sent.is_empty());
    Ok(())
}

fn observer_binding() -> Attachment {
    Attachment {
        session: SessionId::generate(),
        stream: StreamId::generate(),
        mode: AttachMode::Observer,
        attachment: AttachmentId::generate(),
        high_water: Sequence::new(8),
    }
}

#[tokio::test]
async fn eight_received_six_applied_never_ack_or_resume_beyond_six() -> Result<(), Box<dyn Error>> {
    let binding = observer_binding();
    let (mut client, mut sent) = connected(&binding).await?;
    for sequence in 1..=6 {
        let item = client.receive().await?.ok_or("missing applied event")?;
        assert_eq!(item.delivery, Delivery::Deliver { sequence });
        client.confirm_processed(&item)?;
    }
    let seventh = client.receive().await?.ok_or("missing seventh event")?;
    let eighth = client.receive().await?.ok_or("missing eighth event")?;
    assert_eq!(seventh.delivery, Delivery::Deliver { sequence: 7 });
    assert_eq!(eighth.delivery, Delivery::Deliver { sequence: 8 });
    let id = client.acknowledge_confirmed(3).await?.ok_or("ACK absent")?;
    let Frame::Control(Envelope {
        header,
        message: Control::Ack(ack),
    }) = sent.try_recv()?
    else {
        return Err("ACK absent on carrier".into());
    };
    assert_eq!(header.id, id);
    assert_eq!(ack.attachment, binding.attachment);
    assert_eq!(ack.position.stream, binding.stream);
    assert_eq!(ack.position.sequence.get(), 6);
    let gap = client.receive().await?.ok_or("no discontinuity")?;
    assert_eq!(gap.delivery, Delivery::ReplayExpired { resume_from: 6 });
    assert!(client.delivery_interrupted());
    assert_eq!(client.cursor(), Some(ack.position));
    assert_eq!(
        client.confirm_processed(&seventh),
        Err(ClientError::NotPendingConfirmation)
    );
    assert!(client.acknowledge_confirmed(4).await.is_err());
    assert!(sent.is_empty());
    check_resume(&mut client, &binding).await
}
