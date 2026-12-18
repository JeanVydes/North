//! Single-session RAEP exchanges over an injected official carrier.
mod cleanup;
mod invoke;
mod output;

use super::CommandKind;
pub(super) use cleanup::Cleanup;
use cleanup::OwnedSession;
use output::Output;
use raep_client::{
    AssemblyError, Carrier, Client, ClientError, ConnectError, Correlated, Delivery,
    MessageAssembler, NextError, Processed, SendError,
};
use raep_types::{
    AdvertisedCapability, AttachAccess, AttachMode, AttachRequest, Attachment, ClientId, Content,
    ContentPart, Control, DiscoverRequest, Envelope, ErrorCode, Event, ExecutionId,
    ExecutionOutcome, ExtensionContent, ExtensionName, Frame, FrameId, InvocationId, Message,
    MessageId, Negotiate, Request, Response, SessionTarget, StandardErrorCode, SubmitRequest,
};
use std::{
    collections::VecDeque,
    num::NonZeroUsize,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::io::AsyncWrite;

const WINDOW: usize = 16;
const MAX_EVENTS: usize = 65_536;
const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub(super) enum Error<E: std::error::Error + 'static> {
    #[error("RAEP negotiation failed")]
    Connect(#[from] ConnectError<E>),
    #[error("request transmission failed; do not assume non-execution")]
    Send(#[from] SendError<E>),
    #[error("RAEP delivery failed; no automatic resubmission")]
    Receive(#[from] NextError<E>),
    #[error("invalid RAEP delivery state")]
    Client(#[from] ClientError),
    #[error("RAEP acknowledgement failed; no automatic resubmission")]
    Acknowledge(#[source] SendError<E>),
    #[error("inconsistent or oversized message stream")]
    Assembly(#[from] AssemblyError),
    #[error("unable to deliver output; execution not cancelled")]
    Output(#[from] std::io::Error),
    #[error("expected one exact immediate session operation in discovery")]
    Operation,
    #[error("expected valid JSON operation input")]
    Input,
    #[error("invalid request timestamp")]
    Clock,
    #[error("RAEP request rejected: {0:?}")]
    Rejected(StandardErrorCode),
    #[error("RAEP request rejected by an extension")]
    ExtensionRejected,
    #[error("expected a single available agent and a new controller attachment")]
    Binding,
    #[error("unexpected RAEP observation; outcome not confirmed")]
    Protocol,
    #[error("delivery gap; cannot reconstruct the stream from this one-shot invocation")]
    Gap,
    #[error("observation interrupted; outcome not confirmed")]
    Interrupted,
    #[error("observation interrupted; outcome not confirmed")]
    EndOfStream,
    #[error("observation limit reached; outcome not confirmed")]
    Limit,
    #[error("execution cancelled")]
    Cancelled,
    #[error("execution outcome is indeterminate; do not resubmit automatically")]
    Indeterminate,
    #[error("execution failed: {0:?}")]
    Failed(StandardErrorCode),
    #[error("extension execution failed")]
    ExtensionFailed,
    #[error("unsupported control character in output")]
    ControlCharacter,
}

fn timestamp<E: std::error::Error + 'static>() -> Result<i64, Error<E>> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Clock)?;
    i64::try_from(elapsed.as_millis()).map_err(|_| Error::Clock)
}

pub(super) struct Exchange<C: Carrier> {
    client: Client<C>,
    owned: Option<OwnedSession>,
    result: Result<(), Error<C::Error>>,
}

/// Wire name of the daemon's inference selection content. The CLI is kept
/// isolated from the daemon by the dependency graph, so the name is restated
/// here; the product witness exercises both sides together.
const SELECTION_EXTENSION: &str = "north.inference";

/// Typed payload of the inference selection part.
#[derive(serde::Serialize)]
struct SelectionPayload<'a> {
    binding: &'a str,
}

pub(super) async fn execute<C: Carrier>(
    carrier: C,
    command: CommandKind,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<Exchange<C>, Error<C::Error>> {
    let capabilities = match &command {
        CommandKind::Prompt {
            binding: Some(_), ..
        } => vec![AdvertisedCapability::Extension(
            ExtensionName::new(SELECTION_EXTENSION).map_err(|_| Error::Protocol)?,
        )],
        CommandKind::Prompt { binding: None, .. }
        | CommandKind::Discover
        | CommandKind::Invoke(..) => Vec::new(),
    };
    let offer = Negotiate {
        client: ClientId::generate(),
        capabilities,
    };
    let mut client = Client::connect(carrier, offer, WINDOW).await?;
    let mut owned = None;
    let result = run(&mut client, &mut owned, command, output).await;
    Ok(Exchange {
        client,
        owned,
        result,
    })
}

async fn send<C: Carrier>(
    client: &mut Client<C>,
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

async fn next<C: Carrier>(client: &mut Client<C>) -> Result<Processed, Error<C::Error>> {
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

fn reply<E: std::error::Error + 'static>(
    item: Processed,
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

async fn create<C: Carrier>(
    client: &mut Client<C>,
    catalog: &raep_types::DiscoveryResult,
    owned: &mut Option<OwnedSession>,
) -> Result<Attachment, Error<C::Error>> {
    let [agent] = catalog.agents.as_slice() else {
        return Err(Error::Binding);
    };
    let attach = AttachRequest {
        target: SessionTarget::Create(agent.id.clone()),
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

async fn admission<C: Carrier>(
    client: &mut Client<C>,
    submit: &FrameId,
    early: &mut VecDeque<Processed>,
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

async fn run<C: Carrier>(
    client: &mut Client<C>,
    owned: &mut Option<OwnedSession>,
    command: CommandKind,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<C::Error>> {
    let discovery = send(client, Request::Discover(DiscoverRequest {})).await?;
    let Response::Discovery(catalog) = reply(next(client).await?, &discovery)? else {
        return Err(Error::Protocol);
    };
    let (text, selected) = match command {
        CommandKind::Discover => return output::catalog(&catalog, output).await,
        CommandKind::Invoke(id, input) => {
            return invoke::call(client, &catalog, owned, *id, &input, output).await;
        }
        CommandKind::Prompt { text, binding } => (text, binding),
    };
    let binding = create(client, &catalog, owned).await?;
    submit(client, &binding, text, selected, output).await
}

async fn submit<C: Carrier>(
    client: &mut Client<C>,
    binding: &Attachment,
    text: String,
    selected: Option<String>,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<C::Error>> {
    let mut parts = vec![ContentPart::Text(text)];
    if let Some(alias) = &selected {
        let encoded = serde_json::to_string(&SelectionPayload { binding: alias })
            .map_err(|_| Error::Protocol)?;
        let payload = serde_json::from_str(&encoded).map_err(|_| Error::Protocol)?;
        parts.push(ContentPart::Extension(ExtensionContent {
            name: ExtensionName::new(SELECTION_EXTENSION).map_err(|_| Error::Protocol)?,
            payload,
        }));
    }
    let assembler = MessageAssembler::new(
        binding,
        None,
        NonZeroUsize::MIN,
        NonZeroUsize::new(MAX_OUTPUT_BYTES).ok_or(Error::Limit)?,
    );
    let request = SubmitRequest {
        attachment: binding.attachment.clone(),
        invocation: InvocationId::generate(),
        message: Message {
            id: MessageId::generate(),
            content: Content::new(parts).map_err(|_| Error::Limit)?,
        },
    };
    let submit = send(client, Request::Submit(request)).await?;
    let mut early = VecDeque::new();
    let execution = admission(client, &submit, &mut early).await?;
    consume(client, &execution, early, assembler, output).await
}

async fn consume<C: Carrier>(
    client: &mut Client<C>,
    execution: &ExecutionId,
    mut early: VecDeque<Processed>,
    mut assembler: MessageAssembler,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<C::Error>> {
    let mut message = Output::Absent;
    for _ in 0..MAX_EVENTS {
        let item = match early.pop_front() {
            Some(item) => item,
            None => next(client).await?,
        };
        let Frame::Event(frame) = &item.frame else {
            return Err(Error::Protocol);
        };
        if frame.message.execution() != Some(execution) {
            return Err(Error::Protocol);
        }
        if assembler.apply(&item)?.is_some() {
            message = Output::Applied;
        } else if matches!(frame.message, Event::Message(_)) {
            message = Output::Streaming;
        }
        if let Some(result) = output::present(&frame.message, output).await? {
            if !early.is_empty()
                || (matches!(result, ExecutionOutcome::Completed { .. })
                    && matches!(message, Output::Streaming))
            {
                return Err(Error::Protocol);
            }
            client.confirm_processed(&item)?;
            return output::status(result);
        }
        client.confirm_processed(&item)?;
    }
    Err(Error::Limit)
}
