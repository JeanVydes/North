//! Generic RAEP event observation and execution cancellation.

use super::session::{acknowledge, next, open, send};
use super::{Error, MAX_EVENTS, OwnedSession, invoke, output};
use crate::args::{CancelCommand, EventsCommand, SessionOptions, SessionSelection};
use north_domain::NorthDomain;
use north_domain::{
    CancelRequest, DiscoveryResult, Envelope, Event, ExecutionId, ExecutionLifecycle,
    ExecutionObservation, Frame, InvocationId, Request,
};
use raep_client::{Carrier, Client};
use tokio::io::AsyncWrite;

/// Prints RAEP events on the current session stream until the requested
/// count, the terminal event of a selected execution, or transport end.
pub(super) async fn events<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    catalog: &DiscoveryResult,
    owned: &mut Option<OwnedSession>,
    options: &SessionOptions,
    command: EventsCommand,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<C::Error>> {
    let access = if matches!(options.selection, SessionSelection::Existing(_)) {
        north_domain::AttachAccess::Observe
    } else {
        north_domain::AttachAccess::AcquireController
    };
    let _binding = open(client, catalog, owned, options, command.after, access).await?;
    let mut seen = 0usize;
    loop {
        let item = next(client).await?;
        let Frame::Event(envelope) = &item.frame else {
            return Err(Error::Protocol);
        };
        let message = envelope.message.clone();
        // Deliver before acknowledging: the wire acknowledgement is
        // the server-visible commit point and must never precede the
        // consumer-visible write it claims was processed.
        output::event_line(envelope, output).await?;
        client.confirm_processed(&item)?;
        acknowledge(client).await?;
        seen = seen.saturating_add(1);
        if command.count.is_some_and(|limit| seen >= limit) {
            return Ok(());
        }
        if let Some(execution) = &command.execution
            && terminal_for(&message, execution)
        {
            return settled_status(&message);
        }
    }
}

/// Sends one RAEP cancellation request for an execution and prints its
/// correlated protocol response.
pub(super) async fn cancel<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    catalog: &DiscoveryResult,
    owned: &mut Option<OwnedSession>,
    options: &SessionOptions,
    command: CancelCommand,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<C::Error>> {
    let binding = open(
        client,
        catalog,
        owned,
        options,
        None,
        north_domain::AttachAccess::AcquireController,
    )
    .await?;
    let request = Request::Cancel(CancelRequest {
        attachment: binding.attachment.clone(),
        invocation: InvocationId::generate(),
        execution: command.execution,
    });
    let id = send(client, request).await?;
    let response = if matches!(options.selection, SessionSelection::Existing(_)) {
        invoke::answer_visible(client, &id, output).await?
    } else {
        invoke::answer(client, &id, |_| {}).await?
    };
    let line = output::json_value(&response)?;
    output::json_line(&line, output).await
}

/// Consumes RAEP events for an asynchronous operation until its terminal
/// execution event, printing every delivered event envelope as JSON.
pub(super) async fn follow_execution<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    execution: &ExecutionId,
    early: Vec<Envelope<Event>>,
    output: &mut (impl AsyncWrite + Unpin),
    undelivered: &mut bool,
) -> Result<(), Error<C::Error>> {
    // Buffered events were confirmed locally (stream bookkeeping) but
    // deliberately not acknowledged on the wire yet. Deliver every early
    // event, including observations after the selected execution's terminal
    // one: stopping at the terminal would silently drop the rest while a
    // cumulative ACK covers the whole confirmed prefix.
    let mut early_terminal = None;
    for envelope in &early {
        output::event_line(envelope, output).await?;
        if early_terminal.is_none() && terminal_for(&envelope.message, execution) {
            early_terminal = Some(envelope.message.clone());
        }
    }
    if !early.is_empty() {
        *undelivered = false;
        acknowledge(client).await?;
    }
    if let Some(message) = &early_terminal {
        return settled_status(message);
    }
    for _ in 0..MAX_EVENTS {
        let item = next(client).await?;
        let Frame::Event(envelope) = &item.frame else {
            return Err(Error::Protocol);
        };
        let message = envelope.message.clone();
        output::event_line(envelope, output).await?;
        client.confirm_processed(&item)?;
        acknowledge(client).await?;
        if terminal_for(&message, execution) {
            return settled_status(&message);
        }
    }
    Err(Error::Limit)
}

fn terminal_for(event: &Event, execution: &ExecutionId) -> bool {
    matches!(
        event,
        Event::Execution(payload)
            if &payload.execution_id == execution
                && matches!(
                    payload.observation,
                    ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled { .. })
                )
    )
}

fn settled_status<E: std::error::Error + 'static>(event: &Event) -> Result<(), Error<E>> {
    match event {
        Event::Execution(payload) => match &payload.observation {
            ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled { outcome }) => {
                output::status(outcome)
            }
            _ => Ok(()),
        },
        _ => Ok(()),
    }
}
