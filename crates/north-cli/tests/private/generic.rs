//! Scripted RAEP peer tests for the generic CLI primitives.

#[path = "generic/peer.rs"]
mod peer;

use super::{Error, execute_with};
use crate::CommandKind;
use crate::args::{
    CancelCommand, EventsCommand, InvokeCommand, ResourceSpec, SessionOptions, SessionSelection,
};
use north_domain::{
    ErrorCode, Event, ExecutionId, ExecutionLifecycle, ExecutionObservation,
    ExecutionObservationPayload, ExecutionOutcome, StandardErrorCode,
};
use peer::{contract, deadline, events, peer};
use std::io;

#[tokio::test]
async fn async_invoke_follows_generic_raep_events() -> Result<(), Error<io::Error>> {
    let execution = ExecutionId::generate();
    let (carrier, seen) = peer(execution.clone(), events(&execution))?;
    let command = CommandKind::Invoke(Box::new(InvokeCommand {
        contract: contract("test.async")?,
        input: "{}".to_owned(),
        resource: ResourceSpec::Session,
        follow: true,
        after: None,
    }));
    let mut output = Vec::new();
    let exchange = execute_with(
        carrier,
        command,
        SessionOptions::default(),
        Vec::new(),
        &mut output,
    )
    .await?;
    let (result, _) = exchange.finish(deadline()).await;
    result?;
    let text = String::from_utf8(output).map_err(|_| Error::Protocol)?;
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 4, "{text}");
    assert!(lines[0].starts_with("{\"started\":"));
    assert!(lines[1].contains("event.execution"));
    assert!(lines[2].contains("event.execution"));
    assert!(lines[3].contains("event.execution"));
    assert!(seen.contains("attach-create"));
    assert!(seen.contains("close"));
    Ok(())
}

#[tokio::test]
async fn service_session_needs_no_agent() -> Result<(), Error<io::Error>> {
    let execution = ExecutionId::generate();
    let (carrier, seen) = peer(execution, vec![])?;
    let command = CommandKind::Invoke(Box::new(InvokeCommand {
        contract: contract("test.echo")?,
        input: "{}".to_owned(),
        resource: ResourceSpec::Session,
        follow: false,
        after: None,
    }));
    let mut output = Vec::new();
    let exchange = execute_with(
        carrier,
        command,
        SessionOptions {
            selection: SessionSelection::Service,
            ..SessionOptions::default()
        },
        Vec::new(),
        &mut output,
    )
    .await?;
    let (result, _) = exchange.finish(deadline()).await;
    result?;
    let text = String::from_utf8(output).map_err(|_| Error::Protocol)?;
    assert_eq!(text.trim(), "{}");
    assert!(seen.contains("attach-create-service"));
    Ok(())
}

#[tokio::test]
async fn events_reattaches_existing_session_and_stops_at_terminal() -> Result<(), Error<io::Error>>
{
    let execution = ExecutionId::generate();
    let (mut carrier, seen) = peer(execution.clone(), vec![])?;
    carrier.pending.extend(events(&execution));
    let session = carrier.binding.session.clone();
    let command = CommandKind::Events(EventsCommand {
        after: None,
        count: None,
        execution: Some(execution),
    });
    let mut output = Vec::new();
    let exchange = execute_with(
        carrier,
        command,
        SessionOptions {
            selection: SessionSelection::Existing(session),
            ..SessionOptions::default()
        },
        Vec::new(),
        &mut output,
    )
    .await?;
    let (result, report) = exchange.finish(deadline()).await;
    result?;
    assert!(report.close.is_none());
    let text = String::from_utf8(output).map_err(|_| Error::Protocol)?;
    assert_eq!(text.lines().count(), 2, "{text}");
    assert!(seen.contains("attach-existing"));
    assert!(!seen.contains("close"));
    Ok(())
}

#[tokio::test]
async fn cancel_sends_raep_cancel_and_prints_response() -> Result<(), Error<io::Error>> {
    let execution = ExecutionId::generate();
    let (carrier, seen) = peer(execution.clone(), vec![])?;
    let command = CommandKind::Cancel(CancelCommand {
        execution: execution.clone(),
    });
    let mut output = Vec::new();
    let exchange = execute_with(
        carrier,
        command,
        SessionOptions::default(),
        Vec::new(),
        &mut output,
    )
    .await?;
    let (result, _) = exchange.finish(deadline()).await;
    result?;
    let text = String::from_utf8(output).map_err(|_| Error::Protocol)?;
    assert!(text.contains("response.cancellation_requested"), "{text}");
    assert!(text.contains(execution.as_str()), "{text}");
    assert!(seen.contains("cancel"));
    Ok(())
}

struct FailingOutput;

impl tokio::io::AsyncWrite for FailingOutput {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        _: &[u8],
    ) -> std::task::Poll<io::Result<usize>> {
        std::task::Poll::Ready(Err(io::Error::other("output closed")))
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn oversized_buffered_event_is_rejected_without_acknowledging_the_prefix()
-> Result<(), Error<io::Error>> {
    let execution = ExecutionId::generate();
    let oversized = "x".repeat(4 * 1024 * 1024 + 1024);
    let pending = vec![
        Event::Execution(ExecutionObservationPayload {
            execution_id: execution.clone(),
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Active),
        }),
        Event::Execution(ExecutionObservationPayload {
            execution_id: execution.clone(),
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                outcome: ExecutionOutcome::Failed {
                    code: ErrorCode::Standard(StandardErrorCode::BackendFailure),
                    message: oversized,
                    retryable: false,
                },
            }),
        }),
    ];
    let (carrier, seen) = peer(execution.clone(), pending)?;
    let command = CommandKind::Invoke(Box::new(InvokeCommand {
        contract: contract("test.async")?,
        input: "{}".to_owned(),
        resource: ResourceSpec::Session,
        follow: true,
        after: None,
    }));
    let mut output = Vec::new();
    let exchange = execute_with(
        carrier,
        command,
        SessionOptions::default(),
        Vec::new(),
        &mut output,
    )
    .await?;
    let (result, _) = exchange.finish(deadline()).await;
    assert!(matches!(result, Err(Error::Limit)));
    assert!(
        !seen.contains("ack"),
        "cleanup must not acknowledge an undelivered prefix"
    );
    assert!(
        !seen.contains("close"),
        "cleanup must not close past an undelivered prefix"
    );
    assert!(seen.contains("shutdown"));
    Ok(())
}

#[tokio::test]
async fn output_failure_never_acknowledges_buffered_events() -> Result<(), Error<io::Error>> {
    let execution = ExecutionId::generate();
    let (carrier, seen) = peer(execution.clone(), events(&execution))?;
    let command = CommandKind::Invoke(Box::new(InvokeCommand {
        contract: contract("test.async")?,
        input: "{}".to_owned(),
        resource: ResourceSpec::Session,
        follow: true,
        after: None,
    }));
    let mut output = FailingOutput;
    let exchange = execute_with(
        carrier,
        command,
        SessionOptions::default(),
        Vec::new(),
        &mut output,
    )
    .await?;
    let (result, _) = exchange.finish(deadline()).await;
    assert!(matches!(result, Err(Error::Output(_))));
    assert!(
        !seen.contains("ack"),
        "cleanup must not acknowledge buffered undelivered events"
    );
    assert!(
        !seen.contains("close"),
        "cleanup must not close past an undelivered confirmed prefix"
    );
    assert!(seen.contains("shutdown"));
    Ok(())
}

#[tokio::test]
async fn submit_keeps_the_session_it_created() -> Result<(), Error<io::Error>> {
    let execution = ExecutionId::generate();
    let (carrier, seen) = peer(execution.clone(), vec![])?;
    let command = CommandKind::Submit {
        text: "hello".to_owned(),
        binding: None,
    };
    let mut output = Vec::new();
    let exchange = execute_with(
        carrier,
        command,
        SessionOptions::default(),
        Vec::new(),
        &mut output,
    )
    .await?;
    let (result, _) = exchange.finish(deadline()).await;
    result?;
    let text = String::from_utf8(output).map_err(|_| Error::Protocol)?;
    assert!(text.contains(execution.as_str()), "{text}");
    assert!(seen.contains("attach-create-service"));
    assert!(seen.contains("submit"));
    assert!(!seen.contains("close"), "submit must not close its session");
    Ok(())
}
