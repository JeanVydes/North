//! RAEP session lifecycle and request/response helpers.

use super::{Error, OwnedSession, WINDOW};
use crate::args::{SessionOptions, SessionSelection};
use north_domain::NorthDomain;
use north_domain::{
    AgentId, AttachAccess, AttachMode, AttachRequest, Attachment, Control, Envelope, ErrorCode,
    ExecutionId, Frame, FrameId, InvocationId, NorthSessionTarget, Request, Response,
    SessionTarget, StreamPosition,
};
use raep_client::{Carrier, Client, Correlated, Delivery, Processed};
use std::{
    collections::VecDeque,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) fn timestamp<E: std::error::Error + 'static>() -> Result<i64, Error<E>> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Clock)?;
    i64::try_from(elapsed.as_millis()).map_err(|_| Error::Clock)
}

/// Sends the wire acknowledgement for everything confirmed so far.
/// Callers must confirm only after the consumer has actually received
/// the content; acknowledgement is the server-visible commit point.
pub(super) async fn acknowledge<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
) -> Result<(), Error<C::Error>> {
    client
        .acknowledge_confirmed(timestamp()?)
        .await
        .map_err(Error::Acknowledge)?
        .ok_or(Error::Protocol)?;
    Ok(())
}

pub(super) async fn send<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    request: Request,
) -> Result<FrameId, Error<C::Error>> {
    Ok(client
        .send(Envelope::new(
            FrameId::generate(),
            timestamp()?,
            (),
            request,
        ))
        .await?)
}

pub(super) async fn next<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
) -> Result<Processed<NorthDomain>, Error<C::Error>> {
    for _ in 0..WINDOW {
        let item = client.receive().await?.ok_or(Error::EndOfStream)?;
        match (&item.frame, &item.delivery) {
            (Frame::Control(frame), Delivery::Unsequenced)
                if matches!(frame.message, Control::Heartbeat(_)) => {}
            (Frame::Event(_), Delivery::Duplicate { .. }) => {}
            (Frame::Response(_), Delivery::Unsequenced)
            | (Frame::Event(_), Delivery::Deliver { .. }) => return Ok(item),
            (
                _,
                Delivery::Gap { .. } | Delivery::Expired { .. } | Delivery::ReplayExpired { .. },
            ) => return Err(Error::Gap),
            _ => return Err(Error::Interrupted),
        }
    }
    Err(Error::Limit)
}

pub(super) fn reply<E: std::error::Error + 'static>(
    item: Processed<NorthDomain>,
    expected: &FrameId,
) -> Result<Response, Error<E>> {
    match (item.frame, item.correlation) {
        (Frame::Response(response), Correlated::Answer { request, .. }) if request == *expected => {
            match response.message {
                Response::Rejected(error) => match error.code {
                    ErrorCode::Standard(code) => Err(Error::Rejected(code)),
                    ErrorCode::Extension(_) => Err(Error::ExtensionRejected),
                },
                other => Ok(other),
            }
        }
        _ => Err(Error::Protocol),
    }
}

fn print_binding(binding: &Attachment) {
    eprintln!(
        "north: session {} attachment {} stream {}",
        binding.session, binding.attachment, binding.stream
    );
}

/// Opens the selected session: attaches to an existing session or creates a
/// fresh controller attachment on the selected discovered agent or service.
pub(super) async fn open<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    catalog: &north_domain::DiscoveryResult,
    owned: &mut Option<OwnedSession>,
    options: &SessionOptions,
    after: Option<StreamPosition>,
    access: AttachAccess,
) -> Result<Attachment, Error<C::Error>> {
    if let SessionSelection::Existing(session) = &options.selection {
        if owned.is_some() {
            return Err(Error::Options);
        }
        let effective = options.access.clone().unwrap_or(access);
        let binding = attach_existing(client, session, after, effective).await?;
        if options.print_session {
            print_binding(&binding);
        }
        *owned = Some(OwnedSession::reattached(&binding));
        return Ok(binding);
    }
    if after.is_some() {
        // The parser admits replay cursors only for existing sessions;
        // reaching creation with one is an internal invariant break.
        return Err(Error::Options);
    }
    let target = match &options.selection {
        SessionSelection::Agent(agent) => NorthSessionTarget::Agent(agent.clone()),
        SessionSelection::Service => NorthSessionTarget::Service,
        SessionSelection::New => NorthSessionTarget::Agent(select_agent(catalog, None)?),
        SessionSelection::Existing(_) => return Err(Error::Options),
    };
    let binding = create(client, target, owned).await?;
    if options.keep_session
        && let Some(session) = owned.as_mut()
    {
        session.keep();
    }
    if options.print_session {
        print_binding(&binding);
    }
    Ok(binding)
}

fn select_agent<E: std::error::Error + 'static>(
    catalog: &north_domain::DiscoveryResult,
    requested: Option<&AgentId>,
) -> Result<AgentId, Error<E>> {
    match requested {
        Some(id) => catalog
            .agents
            .iter()
            .find(|agent| &agent.agent.id == id)
            .map(|agent| agent.agent.id.clone())
            .ok_or(Error::Binding),
        None => match catalog.agents.as_slice() {
            [only] => Ok(only.agent.id.clone()),
            _ => Err(Error::Binding),
        },
    }
}

async fn create<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    target: NorthSessionTarget,
    owned: &mut Option<OwnedSession>,
) -> Result<Attachment, Error<C::Error>> {
    let attach = AttachRequest {
        target: SessionTarget::Create(target),
        access: AttachAccess::AcquireController,
        invocation: InvocationId::generate(),
        after: None,
    };
    let request = send(client, Request::Attach(attach)).await?;
    let Response::Attached(binding) = reply(next(client).await?, &request)? else {
        return Err(Error::Binding);
    };
    let created = OwnedSession::created(&binding);
    if binding.mode != AttachMode::Controller
        || binding.high_water.is_some()
        || !client
            .attachment()
            .is_some_and(|current| created.matches(current))
    {
        return Err(Error::Binding);
    }
    *owned = Some(created);
    Ok(binding)
}

async fn attach_existing<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    session: &north_domain::SessionId,
    after: Option<StreamPosition>,
    access: AttachAccess,
) -> Result<Attachment, Error<C::Error>> {
    let mode = access.mode();
    let request = send(
        client,
        Request::Attach(AttachRequest {
            target: SessionTarget::Existing(session.clone()),
            access,
            invocation: InvocationId::generate(),
            after,
        }),
    )
    .await?;
    let Response::Attached(binding) = reply(next(client).await?, &request)? else {
        return Err(Error::Binding);
    };
    if binding.mode != mode
        || binding.session != *session
        || !client.attachment().is_some_and(|current| {
            current.session == binding.session && current.attachment == binding.attachment
        })
    {
        return Err(Error::Binding);
    }
    Ok(binding)
}

pub(super) async fn admission<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    submit: &FrameId,
    early: &mut VecDeque<Processed<NorthDomain>>,
) -> Result<ExecutionId, Error<C::Error>> {
    // Observations may race acceptance. Do not expose or confirm them before
    // checking their execution against the correlated receipt.
    while early.len() < WINDOW {
        let item = next(client).await?;
        if matches!(item.frame, Frame::Event(_)) {
            early.push_back(item);
        } else if let Response::Accepted(accepted) = reply(item, submit)? {
            return Ok(accepted.execution);
        } else {
            return Err(Error::Protocol);
        }
    }
    Err(Error::Limit)
}
