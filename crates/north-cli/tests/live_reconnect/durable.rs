//! Separate process witness using the same official client as live reconnect.
use super::super::{
    AgentId, AttachAccess, AttachRequest, Endpoint, Envelope, Event, ExecutionId, Frame,
    InvocationId, SessionTarget, StandardCapability, StreamPosition, TestResult, attach, connect,
    expect_replay, submit_and_checkpoint,
};
use raep_types::{
    ErrorCode, ExecutionLifecycle, ExecutionObservation, ExecutionObservationPayload,
    ExecutionOutcome, Response, SessionId, StandardErrorCode, StreamId,
};
use std::{env, fs, path::PathBuf, time::Duration};

#[tokio::test]
#[ignore = "requires two real daemon processes; run tests/durable_restart.py"]
async fn checkpoint() -> TestResult<()> {
    tokio::time::timeout(Duration::from_secs(10), save()).await?
}

#[tokio::test]
#[ignore = "requires two real daemon processes; run tests/durable_restart.py"]
async fn recover() -> TestResult<()> {
    tokio::time::timeout(Duration::from_secs(10), read()).await?
}

fn endpoint() -> TestResult<Endpoint> {
    Ok(Endpoint::new(
        &env::var("NORTH_WITNESS_ORIGIN")?,
        &env::var("NORTH_DAEMON_TOKEN")?,
    )?)
}

async fn save() -> TestResult<()> {
    let endpoint = endpoint()?;
    let mut client = connect(&endpoint).await?;
    assert!(
        client
            .handshake()
            .welcome
            .capabilities
            .contains(StandardCapability::DurableRecovery)
    );
    let binding = attach(
        &mut client,
        AttachRequest {
            target: SessionTarget::Create(AgentId::new("north")?),
            access: AttachAccess::AcquireController,
            invocation: InvocationId::generate(),
            after: None,
        },
    )
    .await?;
    let (mut client, binding) =
        super::super::authority::replace(&endpoint, client, binding).await?;
    let (cursor, execution, unconfirmed) = submit_and_checkpoint(&mut client, &binding).await?;
    let checkpoint = (binding.session, cursor, execution, unconfirmed);
    let path = PathBuf::from(env::var("NORTH_WITNESS_CHECKPOINT")?);
    let incomplete = path.with_extension("pending");
    fs::write(&incomplete, serde_json::to_vec(&checkpoint)?)?;
    fs::rename(incomplete, &path)?;
    if env::var("NORTH_WITNESS_TERMINAL")? == "completed" {
        while let Some(item) = client.receive().await? {
            if matches!(item.frame, Frame::Event(ref event) if event.message.is_terminal()) {
                fs::write(path.with_extension("terminal"), [])?;
                return Ok(());
            }
        }
        return Err("first client did not receive settlement".into());
    }
    Ok(())
}

async fn read() -> TestResult<()> {
    let data = fs::read(env::var("NORTH_WITNESS_CHECKPOINT")?)?;
    let (session, cursor, execution, unconfirmed): (
        SessionId,
        StreamPosition,
        ExecutionId,
        Envelope<Event>,
    ) = serde_json::from_slice(&data)?;
    let mut client = connect(&endpoint()?).await?;
    assert!(
        client
            .handshake()
            .welcome
            .capabilities
            .contains(StandardCapability::DurableRecovery)
    );
    let observe = |after| AttachRequest {
        target: SessionTarget::Existing(session.clone()),
        access: AttachAccess::Observe,
        invocation: InvocationId::generate(),
        after: Some(after),
    };
    let foreign = StreamPosition {
        stream: StreamId::generate(),
        sequence: cursor.sequence,
    };
    let id = client
        .send(super::super::request(raep_types::Request::Attach(observe(
            foreign,
        ))))
        .await?;
    let response = client
        .receive()
        .await?
        .ok_or("missing invalid cursor rejection")?;
    let Frame::Response(response) = response.frame else {
        return Err("received unsolicited replay".into());
    };
    assert_eq!(response.header.metadata.request, id);
    assert!(matches!(&response.message, Response::Rejected(error)
        if error.code == ErrorCode::Standard(StandardErrorCode::InvalidPrecondition)));
    let binding = attach(&mut client, observe(cursor.clone())).await?;
    assert_eq!(binding.session, session);
    assert_eq!(binding.stream, cursor.stream);
    expect_replay(&mut client, &unconfirmed).await?;
    for _ in 0..16 {
        let item = client
            .receive()
            .await?
            .ok_or("recovery stopped before settlement")?;
        let Frame::Event(event) = &item.frame else {
            return Err("unexpected recovery frame".into());
        };
        assert_eq!(event.message.execution(), Some(&execution));
        if event.message.is_terminal() {
            let Event::Execution(ExecutionObservationPayload {
                observation:
                    ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled { outcome }),
                ..
            }) = &event.message
            else {
                return Err("invalid terminal event".into());
            };
            match env::var("NORTH_WITNESS_TERMINAL")?.as_str() {
                "completed" => assert!(matches!(outcome, ExecutionOutcome::Completed { .. })),
                "indeterminate" => assert!(matches!(outcome, ExecutionOutcome::Failed { code, .. }
                    if *code == ErrorCode::Standard(StandardErrorCode::Indeterminate))),
                _ => return Err("invalid terminal expectation".into()),
            }
            client.shutdown().await?;
            return Ok(());
        }
        client.confirm_processed(&item)?;
    }
    Err("recovery limit reached".into())
}

#[tokio::test]
#[ignore = "requires a seeded reservation and real northd; run tests/durable_restart.py"]
async fn missing_receipt() -> TestResult<()> {
    tokio::time::timeout(Duration::from_secs(10), retry_without_receipt()).await?
}

async fn retry_without_receipt() -> TestResult<()> {
    let data = fs::read(env::var("NORTH_WITNESS_CHECKPOINT")?)?;
    let (session, mut submit): (SessionId, raep_types::SubmitRequest) =
        serde_json::from_slice(&data)?;
    let mut client = connect(&endpoint()?).await?;
    assert!(
        client
            .handshake()
            .welcome
            .capabilities
            .contains(StandardCapability::DurableRecovery)
    );
    let binding = attach(
        &mut client,
        AttachRequest {
            target: SessionTarget::Existing(session.clone()),
            access: AttachAccess::AcquireController,
            invocation: InvocationId::generate(),
            after: None,
        },
    )
    .await?;
    assert_eq!(binding.session, session);
    submit.attachment = binding.attachment;
    let id = client
        .send(super::super::request(raep_types::Request::Submit(submit)))
        .await?;
    let item = client
        .receive()
        .await?
        .ok_or("missing reconciliation response")?;
    let Frame::Response(response) = item.frame else {
        return Err("unadmitted execution produced an event".into());
    };
    assert_eq!(response.header.metadata.request, id);
    assert!(
        matches!(&response.message, Response::Rejected(error)
        if error.code == ErrorCode::Standard(StandardErrorCode::Indeterminate)),
        "{:?}",
        response.message
    );
    client.shutdown().await?;
    Ok(())
}
