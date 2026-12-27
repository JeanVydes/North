//! Tests for `north_domain_wasm::protocol`: exhaustive `Delivery`
//! classification (`102-02`) and recoverable `ConfirmationBackpressure`
//! handling across a full 16-slot RAEP confirmation window (`102-01`).

use north_domain::{
    AttachAccess, AttachMode, Attachment, AttachmentId, CapabilitySet, ClientId, ConnectionId,
    Control, Correlation, Domain, Envelope, EventPosition, ExecutionId, ExecutionLifecycle,
    FrameId, Hello, HelloLimits, InvocationId, Negotiate, NorthDomain, Request, Sequence,
    SessionId, StreamId, StreamPosition, Welcome,
};
use north_domain_wasm::protocol::{DeliveryAction, classify_delivery, is_recoverable_next_error};
use raep_client::{CancelSafeRead, Carrier, Client, ClientError, Delivery, NextError};
use raep_types::{
    AttachRequest, Event, ExecutionObservation, ExecutionObservationPayload, Frame, Response,
    SessionTarget,
};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const CONFIRM_WINDOW: usize = 16;

#[derive(Clone, Default)]
struct ScriptCarrier {
    inbound: Arc<Mutex<VecDeque<Frame<NorthDomain>>>>,
}

impl ScriptCarrier {
    fn push(&self, frame: Frame<NorthDomain>) {
        self.inbound
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(frame);
    }

    fn handshake() -> TestResult<Self> {
        let carrier = Self::default();
        let identity = NorthDomain::identity()?;
        carrier.push(
            Envelope::new(
                FrameId::generate(),
                0,
                (),
                Control::Hello(Hello {
                    server_version: "peer".to_owned(),
                    domain: identity.clone(),
                    capabilities: Vec::new(),
                    limits: HelloLimits {
                        max_frame_bytes: 65_536,
                        replay_buffer_events: u64::try_from(CONFIRM_WINDOW)?,
                    },
                }),
            )
            .into(),
        );
        carrier.push(
            Envelope::new(
                FrameId::generate(),
                0,
                (),
                Control::Welcome(Welcome {
                    connection: ConnectionId::generate(),
                    domain: identity,
                    capabilities: CapabilitySet::new(),
                }),
            )
            .into(),
        );
        Ok(carrier)
    }
}

impl CancelSafeRead<NorthDomain> for ScriptCarrier {}

impl Carrier<NorthDomain> for ScriptCarrier {
    type Error = std::io::Error;

    fn send(
        &mut self,
        _frame: Frame<NorthDomain>,
    ) -> impl std::future::Future<Output = Result<(), Self::Error>> + Send {
        std::future::ready(Ok(()))
    }

    fn recv(
        &mut self,
    ) -> impl std::future::Future<Output = Result<Option<Frame<NorthDomain>>, Self::Error>> + Send
    {
        std::future::ready(Ok(self
            .inbound
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()))
    }
}

fn sequenced_event(
    session: &SessionId,
    stream: &StreamId,
    seq: u64,
) -> TestResult<Frame<NorthDomain>> {
    let metadata = EventPosition {
        session: session.clone(),
        position: StreamPosition {
            stream: stream.clone(),
            sequence: Sequence::new(seq).ok_or("nonzero seq")?,
        },
        request: None,
    };
    let execution_id = ExecutionId::new(format!("exec-{seq}"))?;
    Ok(Envelope::new(
        FrameId::generate(),
        0,
        metadata,
        Event::Execution(ExecutionObservationPayload {
            execution_id,
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Active),
        }),
    )
    .into())
}

#[test]
fn classify_delivery_preserves_every_variant_semantics() {
    assert_eq!(
        classify_delivery(&Delivery::Deliver { sequence: 7 }),
        DeliveryAction::Deliver { sequence: 7 }
    );
    assert_eq!(
        classify_delivery(&Delivery::Unsequenced),
        DeliveryAction::Unsequenced
    );
    assert_eq!(
        classify_delivery(&Delivery::Duplicate { sequence: 7 }),
        DeliveryAction::Ignore
    );
    assert_eq!(
        classify_delivery(&Delivery::Expired { sequence: 1 }),
        DeliveryAction::Ignore
    );
    assert_eq!(
        classify_delivery(&Delivery::StaleGeneration { generation: 0 }),
        DeliveryAction::Ignore
    );
    assert_eq!(
        classify_delivery(&Delivery::Gap {
            resume_from: 4,
            next: 9,
        }),
        DeliveryAction::Gap {
            resume_from: 4,
            next: 9,
        }
    );
    assert_eq!(
        classify_delivery(&Delivery::ReplayExpired { resume_from: 2 }),
        DeliveryAction::ReplayExpired { resume_from: 2 }
    );
    assert_eq!(
        classify_delivery(&Delivery::Interrupted),
        DeliveryAction::Interrupted
    );
}

#[test]
fn only_confirmation_backpressure_is_recoverable() {
    let recoverable: NextError<std::io::Error> =
        NextError::Client(ClientError::ConfirmationBackpressure);
    assert!(is_recoverable_next_error(&recoverable));

    let fatal_client: NextError<std::io::Error> =
        NextError::Client(ClientError::NotPendingConfirmation);
    assert!(!is_recoverable_next_error(&fatal_client));

    let fatal_carrier: NextError<std::io::Error> =
        NextError::Carrier(std::io::Error::other("socket closed"));
    assert!(!is_recoverable_next_error(&fatal_carrier));
}

#[tokio::test]
async fn confirmation_backpressure_recovers_after_confirming_full_window() -> TestResult {
    let carrier = ScriptCarrier::handshake()?;
    let session = SessionId::generate();
    let stream = StreamId::generate();
    let total = u64::try_from(CONFIRM_WINDOW)?.saturating_add(1);
    let offer = Negotiate {
        client: ClientId::generate(),
        domain: NorthDomain::identity()?,
        capabilities: Vec::new(),
    };
    let mut client = Client::connect(carrier.clone(), offer, CONFIRM_WINDOW).await?;
    let attach_id = client
        .send(Envelope::new(
            FrameId::generate(),
            1,
            (),
            Request::Attach(AttachRequest {
                target: SessionTarget::Existing(session.clone()),
                access: AttachAccess::AcquireController,
                invocation: InvocationId::generate(),
                after: None,
            }),
        ))
        .await?;
    carrier.push(
        Envelope::new(
            FrameId::generate(),
            1,
            Correlation { request: attach_id },
            Response::Attached(Attachment {
                session: session.clone(),
                stream: stream.clone(),
                mode: AttachMode::Controller,
                attachment: AttachmentId::generate(),
                high_water: Sequence::new(total),
            }),
        )
        .into(),
    );
    let _attached = client
        .receive_selectable()
        .await?
        .ok_or("expected attached response")?;
    for seq in 1..=total {
        carrier.push(sequenced_event(&session, &stream, seq)?);
    }

    let mut pending = Vec::with_capacity(CONFIRM_WINDOW);
    for expected in 1..=u64::try_from(CONFIRM_WINDOW)? {
        let processed = client
            .receive_selectable()
            .await?
            .ok_or("expected sequenced frame")?;
        assert_eq!(
            classify_delivery(&processed.delivery),
            DeliveryAction::Deliver { sequence: expected }
        );
        pending.push(processed);
    }

    let Err(err) = client.receive_selectable().await else {
        return Err("17th read must trigger backpressure".into());
    };
    assert!(is_recoverable_next_error(&err));
    assert!(matches!(
        err,
        NextError::Client(ClientError::ConfirmationBackpressure)
    ));

    for processed in &pending {
        client.confirm_processed(processed)?;
    }

    let next = client
        .receive_selectable()
        .await?
        .ok_or("expected 17th frame after draining confirmations")?;
    assert_eq!(
        classify_delivery(&next.delivery),
        DeliveryAction::Deliver { sequence: total }
    );
    Ok(())
}
