//! One text submission over an injected official carrier. The CLI owns only
//! application handoff, never a second replay cursor, journal or frame parser.

mod output;

use raep_client::{
    AssemblyError, Carrier, Client, ClientError, ConnectError, Correlated, Delivery,
    MessageAssembler, NextError, Processed, SendError, ShutdownError,
};
use raep_types::{
    AttachAccess, AttachMode, AttachRequest, Attachment, ClientId, CloseRequest, Content,
    ContentPart, Control, DiscoverRequest, DiscoveryResult, Envelope, ErrorCode, Event,
    ExecutionId, ExecutionOutcome, Frame, FrameId, InvocationId, Message, MessageId, Negotiate,
    Request, Response, SessionTarget, StandardErrorCode, SubmitRequest,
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
    #[error("RAEP shutdown failed")]
    Shutdown(#[from] ShutdownError<E>),
    #[error("invalid RAEP delivery state")]
    Client(#[from] ClientError),
    #[error("inconsistent or oversized message stream")]
    Assembly(#[from] AssemblyError),
    #[error("unable to deliver output; execution not cancelled")]
    Output(#[from] std::io::Error),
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
    #[error("unsupported control character in model output")]
    ControlCharacter,
}

fn timestamp<E: std::error::Error + 'static>() -> Result<i64, Error<E>> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Clock)?;
    i64::try_from(elapsed.as_millis()).map_err(|_| Error::Clock)
}

pub(super) async fn prompt<C: Carrier>(
    carrier: C,
    text: String,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<C::Error>> {
    let mut client = connect(carrier).await?;
    let result = run(&mut client, text, output).await;
    let closed = client.shutdown().await;
    result?;
    closed?;
    Ok(())
}

pub(super) async fn connect<C: Carrier>(carrier: C) -> Result<Client<C>, Error<C::Error>> {
    let offer = Negotiate {
        client: ClientId::generate(),
        capabilities: Vec::new(),
    };
    Ok(Client::connect(carrier, offer, WINDOW).await?)
}

pub(super) async fn send<C: Carrier>(
    client: &mut Client<C>,
    request: Request,
) -> Result<FrameId, Error<C::Error>> {
    let frame = Envelope::new(FrameId::generate(), timestamp()?, (), request);
    Ok(client.send(frame).await?)
}

pub(super) async fn next<C: Carrier>(client: &mut Client<C>) -> Result<Processed, Error<C::Error>> {
    for _ in 0..WINDOW {
        let item = client.receive().await?.ok_or(Error::Interrupted)?;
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

pub(super) async fn discover<C: Carrier>(
    client: &mut Client<C>,
) -> Result<DiscoveryResult, Error<C::Error>> {
    let discovery = send(client, Request::Discover(DiscoverRequest {})).await?;
    let Response::Discovery(catalog) = reply(next(client).await?, &discovery)? else {
        return Err(Error::Binding);
    };
    Ok(catalog)
}

async fn create<C: Carrier>(client: &mut Client<C>) -> Result<Attachment, Error<C::Error>> {
    let catalog = discover(client).await?;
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
    if binding.mode != AttachMode::Controller || binding.high_water.is_some() {
        return Err(Error::Binding);
    }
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
    text: String,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<C::Error>> {
    let binding = create(client).await?;
    let result = submit(client, &binding, text, output).await;
    // Close only this one-shot session, never a session supplied by a user.
    // A cleanup failure must not disguise a known failure or uncertainty.
    let cleanup = close(client, binding).await;
    result?;
    cleanup
}

async fn close<C: Carrier>(
    client: &mut Client<C>,
    binding: Attachment,
) -> Result<(), Error<C::Error>> {
    let request = Request::Close(CloseRequest {
        attachment: binding.attachment,
        invocation: InvocationId::generate(),
    });
    let id = send(client, request).await?;
    match reply(next(client).await?, &id)? {
        Response::Closed(session) if session == binding.session => Ok(()),
        _ => Err(Error::Protocol),
    }
}

async fn submit<C: Carrier>(
    client: &mut Client<C>,
    binding: &Attachment,
    text: String,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Error<C::Error>> {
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
            content: Content::new(vec![ContentPart::Text(text)]).map_err(|_| Error::Limit)?,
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
            let ack = client.acknowledge_confirmed(timestamp()?).await?;
            ack.ok_or(Error::Protocol)?;
            return output::status(result);
        }
        client.confirm_processed(&item)?;
    }
    Err(Error::Limit)
}

// A terminal may arrive without any message. Only an unfinished message
// contradicts successful delivery; failure can legitimately end mid-message.
enum Output {
    Absent,
    Streaming,
    Applied,
}
