//! Single-session RAEP exchanges over an injected official carrier.
mod assembly;
mod cleanup;
mod events;
mod invoke;
mod output;
mod prompt;
mod session;

use super::CommandKind;
use crate::args::{SessionOptions, SessionSelection};
use assembly::NorthAssemblyError as AssemblyError;
pub(super) use cleanup::Cleanup;
use cleanup::OwnedSession;
use north_domain::NorthDomain;
use north_domain::{
    AdvertisedCapability, AttachAccess, ClientId, DiscoverRequest, Domain, ExtensionName,
    Negotiate, Request, Response, StandardErrorCode,
};
use output::Output;
use raep_client::{Carrier, Client, ClientError, ConnectError, NextError, SendError};
use session::{next, open, reply, send};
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
    #[error("expected one exact operation in discovery")]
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
    #[error("invalid command option combination")]
    Options,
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

pub(super) struct Exchange<C: Carrier<NorthDomain>> {
    client: Client<NorthDomain, C>,
    owned: Option<OwnedSession>,
    result: Result<(), Error<C::Error>>,
    /// Whether some event was confirmed locally (advancing the client cursor)
    /// without yet being delivered to the consumer. Cleanup must not send a
    /// cumulative ACK or close while this is true.
    undelivered: bool,
}

#[cfg(test)]
#[cfg(test)]
pub(super) async fn execute<C: Carrier<NorthDomain>>(
    carrier: C,
    command: CommandKind,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<Exchange<C>, Error<C::Error>> {
    execute_with(
        carrier,
        command,
        SessionOptions::default(),
        Vec::new(),
        output,
    )
    .await
}

pub(super) async fn execute_with<C: Carrier<NorthDomain>>(
    carrier: C,
    command: CommandKind,
    mut options: SessionOptions,
    offers: Vec<ExtensionName>,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<Exchange<C>, Error<C::Error>> {
    // `prompt` and `submit` are the stock direct-inference projection over a
    // service session. They never create an agent-labelled session, which
    // would silently bypass an agent definition.
    if matches!(
        &command,
        CommandKind::Prompt { .. } | CommandKind::Submit { .. }
    ) {
        match options.selection {
            SessionSelection::New => options.selection = SessionSelection::Service,
            SessionSelection::Agent(_) => return Err(Error::Options),
            SessionSelection::Service | SessionSelection::Existing(_) => {}
        }
    }
    let mut offered = offers;
    if matches!(
        &command,
        CommandKind::Prompt {
            binding: Some(_),
            ..
        }
    ) {
        let name = ExtensionName::new(north_selection::EXTENSION).map_err(|_| Error::Protocol)?;
        if !offered.contains(&name) {
            offered.push(name);
        }
    }
    let capabilities = offered
        .into_iter()
        .map(AdvertisedCapability::Extension)
        .collect();
    let offer = Negotiate {
        client: ClientId::generate(),
        domain: NorthDomain::identity().map_err(|_| Error::Protocol)?,
        capabilities,
    };
    let mut client = Client::connect(carrier, offer, WINDOW).await?;
    let mut owned = None;
    let mut undelivered = false;
    let result = run(
        &mut client,
        &mut owned,
        command,
        &options,
        output,
        &mut undelivered,
    )
    .await;
    Ok(Exchange {
        client,
        owned,
        result,
        undelivered,
    })
}

async fn run<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    owned: &mut Option<OwnedSession>,
    command: CommandKind,
    options: &SessionOptions,
    output: &mut (impl AsyncWrite + Unpin),
    undelivered: &mut bool,
) -> Result<(), Error<C::Error>> {
    let discovery = send(client, Request::Discover(DiscoverRequest {})).await?;
    let Response::Discovery(catalog) = reply(next(client).await?, &discovery)? else {
        return Err(Error::Protocol);
    };
    match command {
        CommandKind::Discover => output::catalog(&catalog, output).await,
        CommandKind::Prompt { text, binding } => {
            let attached = open(
                client,
                &catalog,
                owned,
                options,
                None,
                AttachAccess::AcquireController,
            )
            .await?;
            prompt::submit(client, &attached, text, binding, output).await
        }
        CommandKind::Submit { text, binding } => {
            let attached = open(
                client,
                &catalog,
                owned,
                options,
                None,
                AttachAccess::AcquireController,
            )
            .await?;
            prompt::submit_only(client, &attached, text, binding, owned, output).await
        }
        CommandKind::Invoke(command) => {
            invoke::call(
                client,
                &catalog,
                owned,
                options,
                *command,
                output,
                undelivered,
            )
            .await
        }
        CommandKind::Events(command) => {
            events::events(client, &catalog, owned, options, command, output).await
        }
        CommandKind::Cancel(command) => {
            events::cancel(client, &catalog, owned, options, command, output).await
        }
    }
}

/// Forwards local extension administration to the sibling daemon process.
pub(super) fn forward_extensions(
    args: &[std::ffi::OsString],
) -> Result<std::process::ExitCode, std::io::Error> {
    let exe = std::env::current_exe()?;
    let northd = exe
        .parent()
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "northd sibling not found")
        })?
        .join("northd");
    let status = std::process::Command::new(&northd).args(args).status()?;
    Ok(
        match status.code().and_then(|code| u8::try_from(code).ok()) {
            Some(code) => std::process::ExitCode::from(code),
            None => std::process::ExitCode::FAILURE,
        },
    )
}

#[cfg(test)]
#[path = "../tests/private/generic.rs"]
mod generic_tests;
