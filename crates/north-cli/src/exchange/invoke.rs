//! Generic immediate and asynchronous operation invocation.
//!
//! The carrier bounds frames; only the official RAEP invocation fields own
//! JSON, never the application domain.
use super::session::{next, open, reply, send, timestamp};
use super::{Error, MAX_EVENTS, OwnedSession, events, output};
use crate::args::{InvokeCommand, ResourceSpec, SessionOptions};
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
        let (response, early) = answer_events(client, &id).await?;
        if let Response::Invoked(InvocationOutcome::Started(execution)) = &response {
            let line = serde_json::to_string(&InvocationOutcome::<()>::Started(execution.clone()))
                .map_err(|_| Error::Protocol)?;
            output::json_line(&line, output).await?;
            match events::follow_execution(client, execution, early, output).await {
                Ok(()) => return Ok(()),
                Err(error) => return Err(error),
            }
        }
        response
    } else {
        answer(client, &id, |_| {}).await?
    };
    match response {
        Response::Invoked(InvocationOutcome::Returned(value)) => {
            let line = serde_json::to_string(&value).map_err(|_| Error::Protocol)?;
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
            let line = serde_json::to_string(&InvocationOutcome::<()>::Started(execution))
                .map_err(|_| Error::Protocol)?;
            output::json_line(&line, output).await
        }
        _ => Err(Error::Protocol),
    }
}

// Only the correlated response is output. Deliberately consume unrelated
// observations on our own disposable stream, including those racing Close.
// The official client checks stream identity and contiguous processing.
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
        client
            .acknowledge_confirmed(timestamp()?)
            .await
            .map_err(Error::Acknowledge)?
            .ok_or(Error::Protocol)?;
    }
    Err(Error::Limit)
}

/// Like [`answer`], but keeps event envelopes that raced the response so a
/// following observation starts from the exact delivered stream.
async fn answer_events<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    id: &FrameId,
) -> Result<(Response, Vec<north_domain::Envelope<north_domain::Event>>), Error<C::Error>> {
    let mut events = Vec::new();
    for _ in 0..MAX_EVENTS {
        let item = next(client).await?;
        match &item.frame {
            Frame::Event(envelope) => {
                if events.len() >= MAX_EARLY_EVENTS {
                    return Err(Error::Limit);
                }
                events.push(envelope.clone());
                client.confirm_processed(&item)?;
                client
                    .acknowledge_confirmed(timestamp()?)
                    .await
                    .map_err(Error::Acknowledge)?
                    .ok_or(Error::Protocol)?;
            }
            _ => return reply(item, id).map(|response| (response, events)),
        }
    }
    Err(Error::Limit)
}
