//! A persisted session does not make its volatile RAEP stream durable.

use super::{TestResult, attach, connect, request};
use raep_net::Endpoint;
use raep_types::{
    AttachAccess, AttachMode, AttachRequest, Attachment, ErrorCode, Frame, InvocationId, Request,
    Response, SessionId, SessionTarget, StandardCapability, StandardErrorCode, StreamId,
    StreamPosition,
};
use std::{env, fs, time::Duration};

pub(super) fn save(binding: &Attachment, cursor: &StreamPosition) -> TestResult<()> {
    let checkpoint = format!(
        "{}\n{}\n{}",
        binding.session.as_str(),
        cursor.stream.as_str(),
        cursor.sequence
    );
    fs::write(env::var("NORTH_WITNESS_CHECKPOINT")?, checkpoint)?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires two real daemon processes; run tests/first_inference.py --live-reconnect"]
async fn stale_cursor() -> TestResult<()> {
    tokio::time::timeout(Duration::from_secs(12), observe_restart()).await?
}

async fn observe_restart() -> TestResult<()> {
    let data = fs::read_to_string(env::var("NORTH_WITNESS_CHECKPOINT")?)?;
    let mut fields = data.lines();
    let session = SessionId::new(fields.next().ok_or("missing session")?)?;
    let cursor = StreamPosition {
        stream: StreamId::new(fields.next().ok_or("missing stream")?)?,
        sequence: fields.next().ok_or("missing position")?.parse()?,
    };
    assert!(fields.next().is_none());
    let endpoint = Endpoint::new(
        &env::var("NORTH_WITNESS_ORIGIN")?,
        &env::var("NORTH_DAEMON_TOKEN")?,
    )?;
    let mut client = connect(&endpoint).await?;
    assert!(
        !client
            .handshake()
            .welcome
            .capabilities
            .contains(StandardCapability::DurableRecovery)
    );
    let observe = |after| AttachRequest {
        target: SessionTarget::Existing(session.clone()),
        access: AttachAccess::Observe,
        invocation: InvocationId::generate(),
        after,
    };
    let id = client
        .send(request(Request::Attach(observe(Some(cursor.clone())))))
        .await?;
    let item = client
        .receive()
        .await?
        .ok_or("missing stale cursor rejection")?;
    let Frame::Response(response) = item.frame else {
        return Err("unexpected event before restart attachment".into());
    };
    assert_eq!(response.header.metadata.request, id);
    let Response::Rejected(error) = response.message else {
        return Err("previous process cursor accepted".into());
    };
    assert_eq!(
        error.code,
        ErrorCode::Standard(StandardErrorCode::InvalidPrecondition)
    );
    assert!(client.attachment().is_none());
    let binding = attach(&mut client, observe(None)).await?;
    assert_eq!(binding.mode, AttachMode::Observer);
    assert_eq!(binding.session, session);
    assert_ne!(binding.stream, cursor.stream);
    assert!(binding.high_water.is_none());
    client.shutdown().await?;
    Ok(())
}

#[path = "durable.rs"]
mod durable;
