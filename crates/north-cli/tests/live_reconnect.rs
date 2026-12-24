//! Real-daemon witness launched by `tests/first_inference.py`.

#[path = "live_reconnect/authority.rs"]
mod authority;
#[path = "live_reconnect/detach.rs"]
mod detach;
#[path = "live_reconnect/restart.rs"]
mod restart;

use north_domain::Domain;
use north_domain::NorthDomain;
use north_domain::{
    AdvertisedCapability, AgentId, AttachAccess, AttachMode, AttachRequest, Attachment, ClientId,
    DetachRequest, Envelope, ErrorCode, Event, ExecutionId, ExecutionLifecycle,
    ExecutionObservation, ExecutionObservationPayload, ExecutionOutcome, Frame, FrameId,
    InvocationId, Message, Negotiate, Request, Response, SessionTarget, StandardCapability,
    StandardErrorCode, StreamPosition, SubmitRequest,
};
use raep_client::{Client, Delivery};
use raep_net::{Endpoint, NetworkCarrier};
use std::{error::Error, time::Duration};

async fn connect(
    endpoint: &Endpoint,
) -> Result<Client<NorthDomain, NetworkCarrier<NorthDomain>>, Box<dyn Error>> {
    Ok(Client::connect(
        endpoint.websocket::<NorthDomain>().await?,
        Negotiate {
            client: ClientId::generate(),
            domain: NorthDomain::identity()?,
            capabilities: vec![AdvertisedCapability::Known(
                StandardCapability::DurableRecovery,
            )],
        },
        16,
    )
    .await?)
}

fn request(message: Request) -> Envelope<Request> {
    Envelope::new(FrameId::generate(), 0, (), message)
}

#[tokio::test]
#[ignore = "requires a real daemon and held SSE peer; run tests/first_inference.py --live-reconnect"]
async fn live_reconnect() -> Result<(), Box<dyn Error>> {
    tokio::time::timeout(Duration::from_secs(20), witness()).await?
}

type TestResult<T> = Result<T, Box<dyn Error>>;

async fn attach(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    attach: AttachRequest,
) -> TestResult<Attachment> {
    let attach_id = client.send(request(Request::Attach(attach))).await?;
    let reply = client.receive().await?.ok_or("no Attach response")?;
    let Frame::Response(response) = reply.frame else {
        return Err("expected Attach response".into());
    };
    assert_eq!(response.header.metadata.request, attach_id);
    match response.message {
        Response::Attached(binding) => Ok(binding),
        _ => Err("attachment was rejected".into()),
    }
}

async fn submit_and_checkpoint(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    binding: &Attachment,
) -> TestResult<(StreamPosition, ExecutionId, Envelope<Event>)> {
    let submit = client
        .send(request(Request::Submit(SubmitRequest {
            attachment: binding.attachment.clone(),
            invocation: InvocationId::generate(),
            message: Message::user("live reconnect"),
        })))
        .await?;
    let mut execution = None;
    let mut unconfirmed = None;
    while execution.is_none() || unconfirmed.is_none() {
        let item = client.receive().await?.ok_or("initial delivery stopped")?;
        match &item.frame {
            Frame::Response(response) => {
                assert_eq!(response.header.metadata.request, submit);
                let Response::Accepted(receipt) = &response.message else {
                    return Err("Submit was not accepted".into());
                };
                assert!(execution.replace(receipt.execution.clone()).is_none());
            }
            Frame::Event(event) => match item.delivery {
                Delivery::Deliver { sequence: 1 } => client.confirm_processed(&item)?,
                Delivery::Deliver { sequence: 2 } => {
                    assert!(unconfirmed.replace(event.clone()).is_none());
                }
                Delivery::Deliver { sequence } if sequence > 2 => {}
                _ => return Err("non-contiguous initial delivery".into()),
            },
            _ => return Err("unexpected initial frame".into()),
        }
    }
    assert!(client.acknowledge_confirmed(0).await?.is_some());
    let cursor = client.cursor().ok_or("missing confirmed cursor")?;
    assert_eq!(cursor.sequence.get(), 1);
    assert_eq!(cursor.stream, binding.stream);
    Ok((
        cursor,
        execution.ok_or("no accepted execution")?,
        unconfirmed.ok_or("no unconfirmed frame")?,
    ))
}

async fn expect_replay(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    unconfirmed: &Envelope<Event>,
) -> TestResult<()> {
    let replay = client.receive().await?.ok_or("replay stopped")?;
    assert_eq!(replay.delivery, Delivery::Deliver { sequence: 2 });
    let Frame::Event(event) = &replay.frame else {
        return Err("missing retained event".into());
    };
    assert_eq!(event, unconfirmed);
    client.confirm_processed(&replay)?;
    std::fs::write(std::env::var("NORTH_WITNESS_RELEASE")?, [])?;

    Ok(())
}

async fn expect_settlement(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    execution: &ExecutionId,
) -> TestResult<u64> {
    for sequence in 3..=16 {
        let item = client.receive().await?.ok_or("observation stopped")?;
        assert_eq!(item.delivery, Delivery::Deliver { sequence });
        let Frame::Event(event) = &item.frame else {
            return Err("expected resumed event".into());
        };
        assert_eq!(event.message.execution(), Some(execution));
        if event.message.is_terminal() {
            assert!(matches!(
                event.message,
                Event::Execution(ExecutionObservationPayload {
                    observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                        outcome: ExecutionOutcome::Completed { .. },
                    }),
                    ..
                })
            ));
            return Ok(sequence);
        }
        client.confirm_processed(&item)?;
    }
    Err("execution did not settle within the witness bound".into())
}

// An ACK has no positive response. Wait for the later ordered Detach
// response on the same carrier so closure cannot cancel the queued ACK.
async fn detach_after_ack(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    binding: &Attachment,
    execution: &ExecutionId,
) -> TestResult<()> {
    let id = client
        .send(request(Request::Detach(DetachRequest {
            attachment: binding.attachment.clone(),
        })))
        .await?;
    for _ in 0..16 {
        let item = client.receive().await?.ok_or("no Detach response")?;
        match item.frame {
            Frame::Event(event) => {
                assert!(matches!(item.delivery, Delivery::Deliver { sequence } if sequence > 2));
                assert_eq!(event.message.execution(), Some(execution));
            }
            Frame::Control(control)
                if detach::reader_revoked(
                    &binding.attachment,
                    &control.message,
                    &item.delivery,
                ) => {}
            Frame::Response(response) => {
                assert_eq!(response.header.metadata.request, id);
                assert_eq!(
                    response.message,
                    Response::Detached(binding.attachment.clone())
                );
                return Ok(());
            }
            _ => return Err("unexpected frame while detaching".into()),
        }
    }
    Err("Detach did not settle within the witness bound".into())
}

// The ACK from the first client reclaimed sequence one. A new client
// with no checkpoint must not be silently advanced to the retained tail.
async fn expect_reclaimed_origin(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    binding: &Attachment,
    terminal: u64,
) -> TestResult<()> {
    let id = client
        .send(request(Request::Attach(AttachRequest {
            target: SessionTarget::Existing(binding.session.clone()),
            access: AttachAccess::Observe,
            invocation: InvocationId::generate(),
            after: None,
        })))
        .await?;
    let item = client
        .receive()
        .await?
        .ok_or("no response for reclaimed origin")?;
    let Frame::Response(response) = item.frame else {
        return Err("expected rejection before any observations".into());
    };
    assert_eq!(response.header.metadata.request, id);
    let Response::Rejected(error) = response.message else {
        return Err("server silently accepted a reclaimed origin".into());
    };
    assert_eq!(
        error.code,
        ErrorCode::Standard(StandardErrorCode::ReplayUnavailable)
    );
    let gap = error.replay_gap.ok_or("rejection omitted replay bounds")?;
    assert_eq!(gap.stream, binding.stream);
    assert_eq!(
        gap.high_water
            .ok_or("gap omitted the terminal position")?
            .get(),
        terminal
    );
    assert!(gap.earliest.is_none_or(|earliest| earliest.get() > 1));
    assert!(client.attachment().is_none());
    Ok(())
}

async fn witness() -> Result<(), Box<dyn Error>> {
    let endpoint = Endpoint::new(
        &std::env::var("NORTH_WITNESS_ORIGIN")?,
        &std::env::var("NORTH_DAEMON_TOKEN")?,
    )?;
    let mut first = connect(&endpoint).await?;
    assert!(
        !first
            .handshake()
            .welcome
            .capabilities
            .contains(StandardCapability::DurableRecovery)
    );
    let binding = attach(
        &mut first,
        AttachRequest {
            target: SessionTarget::Create(north_domain::NorthSessionTarget::Agent(AgentId::new(
                "north",
            )?)),
            access: AttachAccess::AcquireController,
            invocation: InvocationId::generate(),
            after: None,
        },
    )
    .await?;
    assert_eq!(binding.mode, AttachMode::Controller);
    let (mut first, binding) = authority::replace(&endpoint, first, binding).await?;
    let old_connection = first.handshake().welcome.connection.clone();
    let (cursor, execution, unconfirmed) = submit_and_checkpoint(&mut first, &binding).await?;
    restart::save(&binding, &cursor)?;
    detach_after_ack(&mut first, &binding, &execution).await?;
    first.shutdown().await?;
    drop(first);

    let mut second = connect(&endpoint).await?;
    assert_ne!(second.handshake().welcome.connection, old_connection);
    let resumed = attach(
        &mut second,
        AttachRequest {
            target: SessionTarget::Existing(binding.session.clone()),
            access: AttachAccess::Observe,
            invocation: InvocationId::generate(),
            after: Some(cursor),
        },
    )
    .await?;
    assert_eq!(resumed.session, binding.session);
    assert_eq!(resumed.stream, binding.stream);
    assert_ne!(resumed.attachment, binding.attachment);
    assert_eq!(resumed.mode, AttachMode::Observer);
    expect_replay(&mut second, &unconfirmed).await?;
    let terminal = expect_settlement(&mut second, &execution).await?;
    let second_connection = second.handshake().welcome.connection.clone();
    second.shutdown().await?;

    let mut third = connect(&endpoint).await?;
    assert_ne!(third.handshake().welcome.connection, old_connection);
    assert_ne!(third.handshake().welcome.connection, second_connection);
    expect_reclaimed_origin(&mut third, &binding, terminal).await?;
    third.shutdown().await?;
    Ok(())
}
