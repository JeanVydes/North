//! Inject carrier faults after a correlated response, not a second RAEP client.

#[path = "cleanup/fixtures.rs"]
mod fixtures;
#[path = "cleanup/invoke.rs"]
mod invoke;
#[path = "cleanup/ownership.rs"]
mod ownership;

use super::{Cause, OwnedSession};
use crate::{
    CommandKind,
    exchange::{Error, execute},
};
pub(super) use fixtures::{Fault, deadline, peer};
pub(super) use north_domain::{
    AttachmentId, CapabilitySet, Idempotency, InvocationMode, OperationContractId,
    OperationDescriptor, ResourceKind, Scope, SessionId, SideEffect,
};
use std::{io, sync::Arc, time::Duration};
use tokio::time::Instant;
#[tokio::test]
async fn cleanup_classifies_reached_failures_without_resubmitting() -> Result<(), Error<io::Error>>
{
    for (fault, ack, close, attempts) in [
        (Fault::Ack, Some(Cause::Transport), None, [1, 0, 1, 1]),
        (Fault::Close, None, Some(Cause::Transport), [1, 1, 1, 1]),
        (
            Fault::CloseResponse,
            None,
            Some(Cause::Transport),
            [1, 1, 1, 1],
        ),
        (Fault::WrongClose, None, Some(Cause::Protocol), [1, 1, 1, 1]),
    ] {
        let carrier = peer(fault);
        let calls = Arc::clone(&carrier.calls);
        let exchange = execute(
            carrier,
            CommandKind::Prompt {
                text: "task".into(),
                binding: None,
            },
            &mut Vec::new(),
        )
        .await?;
        let (result, report) = exchange.finish(deadline()).await;
        result?;
        assert_eq!(
            (report.ack, report.close, report.shutdown),
            (ack, close, None)
        );
        assert_eq!(calls.snapshot(), attempts);
    }
    Ok(())
}

#[tokio::test]
async fn pre_delivery_error_is_not_replaced_by_close_error() -> Result<(), Error<io::Error>> {
    let carrier = peer(Fault::Cancelled);
    let calls = Arc::clone(&carrier.calls);
    let exchange = execute(
        carrier,
        CommandKind::Prompt {
            text: "task".into(),
            binding: None,
        },
        &mut Vec::new(),
    )
    .await?;
    let (result, report) = exchange.finish(deadline()).await;
    assert!(matches!(result, Err(Error::Cancelled)));
    assert_eq!(report.close, Some(Cause::Transport));
    assert_eq!(calls.snapshot(), [1, 1, 1, 1]);
    let carrier = peer(Fault::MissingTerminal);
    let calls = Arc::clone(&carrier.calls);
    let exchange = execute(
        carrier,
        CommandKind::Prompt {
            text: "task".into(),
            binding: None,
        },
        &mut Vec::new(),
    )
    .await?;
    let (result, _) = exchange.finish(deadline()).await;
    assert!(matches!(result, Err(Error::EndOfStream)));
    // EOF retired the carrier; neither another effect nor Close was written.
    assert_eq!(calls.snapshot(), [0, 0, 0, 1]);
    Ok(())
}

#[tokio::test]
async fn flushed_output_survives_shutdown_failure_or_deadline() -> Result<(), Error<io::Error>> {
    for (fault, cause, budget) in [
        (Fault::Shutdown, Cause::Transport, Duration::from_secs(2)),
        (Fault::Stall, Cause::Deadline, Duration::from_millis(100)),
    ] {
        let carrier = peer(fault);
        let calls = Arc::clone(&carrier.calls);
        let mut output = Vec::new();
        let exchange = execute(carrier, CommandKind::Discover, &mut output).await?;
        assert_eq!(output.last(), Some(&b'\n'));
        let (result, report) = exchange.finish(Instant::now() + budget).await;
        result?;
        assert_eq!(report.shutdown, Some(cause));
        assert_eq!(calls.snapshot(), [0, 0, 1, 0]);
    }
    Ok(())
}
