//! Generic immediate and asynchronous operation invocation.
//!
//! The carrier bounds frames; only the official RAEP invocation fields own
//! JSON, never the application domain.
use super::session::{acknowledge, next, open, reply, send};
use super::{Error, MAX_EVENTS, MAX_OUTPUT_BYTES, OwnedSession, events, output};
use crate::args::{InvokeCommand, ResourceSpec, SessionOptions, SessionSelection};
use north_domain::NorthDomain;
use north_domain::{
    DiscoveryResult, Frame, FrameId, InvocationId, InvocationOutcome, InvokeRequest, NorthResource,
    Request, ResourceRef, Response,
};
use raep_client::{Carrier, Client};
use tokio::io::AsyncWrite;

const MAX_EARLY_EVENTS: usize = 4096;

pub(super) async fn call<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    catalog: &DiscoveryResult,
    owned: &mut Option<OwnedSession>,
    options: &SessionOptions,
    command: InvokeCommand,
    output: &mut (impl AsyncWrite + Unpin),
    undelivered: &mut bool,
) -> Result<(), Error<C::Error>> {
    let mut matches = catalog
        .operations
        .iter()
        .filter(|op| op.id == command.contract);
    let descriptor = matches.next().ok_or(Error::Operation)?;
    if matches.next().is_some() || !descriptor.resources.contains(&command.resource.kind()) {
        return Err(Error::Operation);
    }
    let binding = open(
        client,
        catalog,
        owned,
        options,
        command.after.clone(),
        north_domain::AttachAccess::AcquireController,
    )
    .await?;
    let resource = match &command.resource {
        ResourceSpec::Session => ResourceRef::Session(binding.session.clone()),
        ResourceSpec::Server => ResourceRef::Server,
        ResourceSpec::Agent(id) => ResourceRef::Domain(NorthResource::Agent(id.clone())),
        ResourceSpec::Execution(id) => ResourceRef::Execution(id.clone()),
        ResourceSpec::Message(id) => ResourceRef::Domain(NorthResource::Message(id.clone())),
        ResourceSpec::Extension(resource) => ResourceRef::Extension(resource.clone()),
    };
    let input = serde_json::from_str(&command.input).map_err(|_| Error::Input)?;
    let request = InvokeRequest {
        attachment: binding.attachment.clone(),
        invocation: InvocationId::generate(),
        contract: command.contract,
        resource,
        input,
    };
    let id = send(client, Request::Invoke(request)).await?;
    let response = if command.follow {
        let (response, early) = answer_events(client, &id, undelivered).await?;
        if let Response::Invoked(InvocationOutcome::Started(execution)) = &response {
            let line = output::json_value(&InvocationOutcome::<()>::Started(execution.clone()))?;
            output::json_line(&line, output).await?;
            match events::follow_execution(client, execution, early, output, undelivered).await {
                Ok(()) => return Ok(()),
                Err(error) => return Err(error),
            }
        }
        // Immediate result with racing events: deliver all buffered events
        // before acknowledging them. If any write fails, `undelivered`
        // stays true and cleanup refuses to ACK or close past the undelivered
        // prefix.
        for envelope in &early {
            output::event_line(envelope, output).await?;
        }
        if !early.is_empty() {
            *undelivered = false;
            acknowledge(client).await?;
        }
        response
    } else if matches!(options.selection, SessionSelection::Existing(_)) {
        answer_visible(client, &id, output).await?
    } else {
        answer(client, &id, |_| {}).await?
    };
    match response {
        Response::Invoked(InvocationOutcome::Returned(value)) => {
            let line = output::json_value(&value)?;
            output::json_line(&line, output).await
        }
        Response::Invoked(InvocationOutcome::Started(execution)) => {
            if !command.follow {
                if let Some(session) = owned.as_mut() {
                    session.keep();
                }
                eprintln!(
                    "north: session {} attachment {} stream {}",
                    binding.session, binding.attachment, binding.stream
                );
            }
            let line = output::json_value(&InvocationOutcome::<()>::Started(execution))?;
            output::json_line(&line, output).await
        }
        _ => Err(Error::Protocol),
    }
}

// Only the correlated response is output. Deliberately consume unrelated
// observations on our own disposable stream, including those racing Close.
// Callers on pre-existing sessions must use [`answer_visible`] instead:
// there, consumed observations may belong to other work. The official
// client checks stream identity and contiguous processing.
#[derive(Clone, Copy)]
pub(super) enum AnswerPhase {
    Receive,
    Acknowledge,
}

pub(super) async fn answer<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    id: &FrameId,
    mut phase: impl FnMut(AnswerPhase),
) -> Result<Response, Error<C::Error>> {
    for _ in 0..MAX_EVENTS {
        phase(AnswerPhase::Receive);
        let item = next(client).await?;
        if !matches!(item.frame, Frame::Event(_)) {
            return reply(item, id);
        }
        client.confirm_processed(&item)?;
        phase(AnswerPhase::Acknowledge);
        acknowledge(client).await?;
    }
    Err(Error::Limit)
}

/// Like [`answer`] but writes every unrelated observation to the
/// consumer before acknowledging it. Used on pre-existing sessions,
/// where consumed observations may belong to other work and must not
/// vanish silently.
pub(super) async fn answer_visible<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    id: &FrameId,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<Response, Error<C::Error>> {
    for _ in 0..MAX_EVENTS {
        let item = next(client).await?;
        if !matches!(item.frame, Frame::Event(_)) {
            return reply(item, id);
        }
        if let Frame::Event(envelope) = &item.frame {
            output::event_line(envelope, output).await?;
        }
        client.confirm_processed(&item)?;
        acknowledge(client).await?;
    }
    Err(Error::Limit)
}

/// Like [`answer`], but keeps event envelopes that raced the response so a
/// following observation starts from the exact delivered stream.
/// Events are confirmed locally for stream bookkeeping but are not
/// acknowledged on the wire until the caller has delivered them; the
/// aggregate buffer is bounded in bytes, not only in count.
async fn answer_events<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    id: &FrameId,
    undelivered: &mut bool,
) -> Result<(Response, Vec<north_domain::Envelope<north_domain::Event>>), Error<C::Error>> {
    let mut events = Vec::new();
    let mut charged = 0usize;
    for _ in 0..MAX_EVENTS {
        let item = next(client).await?;
        let Frame::Event(envelope) = &item.frame else {
            return reply(item, id).map(|response| (response, events));
        };
        if events.len() >= MAX_EARLY_EVENTS {
            return Err(Error::Limit);
        }
        let remaining = MAX_OUTPUT_BYTES.saturating_sub(charged);
        let size = match north_domain::encoded_len_limited(envelope, remaining) {
            Ok(size) => size,
            Err(north_domain::EncodingError::Limit) => return Err(Error::Limit),
            Err(north_domain::EncodingError::Invalid(_)) => return Err(Error::Protocol),
        };
        let total = charged.checked_add(size).ok_or(Error::Limit)?;
        // Until the caller prints (or deliberately routes) this event, the
        // confirmed client cursor must never be acknowledged by cleanup.
        *undelivered = true;
        client.confirm_processed(&item)?;
        let Frame::Event(envelope) = item.frame else {
            return Err(Error::Protocol);
        };
        charged = total;
        events.push(envelope);
    }
    Err(Error::Limit)
}
