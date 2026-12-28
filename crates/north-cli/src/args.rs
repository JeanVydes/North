//! Typed command model for the headless North CLI.

mod cli;
mod parse;
mod resource;

use super::Error;

use north_selection::BindingAlias;
pub(crate) use parse::parse;

use north_domain::{
    AgentId, AttachAccess, ExecutionId, ExtensionResourceRef, MessageId, NorthResourceKind,
    OperationContractId, ResourceKind, SessionId, StreamPosition,
};
use raep_net::Endpoint;
use std::env;
use std::path::PathBuf;
use std::time::Duration;

/// Default overall command deadline in seconds.
pub(crate) const DEFAULT_TIMEOUT_SECONDS: u64 = 120;
/// Default deadline for event following in seconds.
pub(crate) const STREAM_TIMEOUT_SECONDS: u64 = 600;

/// How a remote command obtains its session. The valid combinations
/// are represented by the type itself; the parser is the single place
/// that maps raw flags onto one of these, and consumers match
/// exhaustively instead of re-validating dispersed fields.
#[derive(Clone, Default)]
pub(crate) enum SessionSelection {
    /// Reattach to an existing session.
    Existing(SessionId),
    /// Create a session on the named discovered agent.
    Agent(AgentId),
    /// Create a service session without an agent or inference.
    Service,
    /// Create on the single discovered agent (or fail if not unique).
    #[default]
    New,
}

/// Session selection and lifecycle options shared by remote commands.
#[derive(Clone, Default)]
pub(crate) struct SessionOptions {
    pub(crate) selection: SessionSelection,
    pub(crate) access: Option<AttachAccess>,
    pub(crate) print_session: bool,
    pub(crate) keep_session: bool,
}

/// Resource selected for one operation invocation.
pub(crate) enum ResourceSpec {
    Session,
    Server,
    Agent(AgentId),
    Execution(ExecutionId),
    Message(MessageId),
    Extension(ExtensionResourceRef),
}

impl ResourceSpec {
    /// Matching RAEP resource kind for preflight validation.
    pub(crate) fn kind(&self) -> ResourceKind {
        match self {
            Self::Session => ResourceKind::Session,
            Self::Server => ResourceKind::Server,
            Self::Agent(_) => ResourceKind::Domain(NorthResourceKind::Agent),
            Self::Execution(_) => ResourceKind::Execution,
            Self::Message(_) => ResourceKind::Domain(NorthResourceKind::Message),
            Self::Extension(resource) => ResourceKind::Extension(resource.kind.clone()),
        }
    }
}

/// Generic operation invocation.
pub(crate) struct InvokeCommand {
    pub(crate) contract: OperationContractId,
    pub(crate) input: String,
    pub(crate) resource: ResourceSpec,
    pub(crate) follow: bool,
    pub(crate) after: Option<StreamPosition>,
}

/// Generic event observation on a session stream.
pub(crate) struct EventsCommand {
    pub(crate) after: Option<StreamPosition>,
    pub(crate) count: Option<usize>,
    pub(crate) execution: Option<ExecutionId>,
}

/// Generic execution cancellation.
pub(crate) struct CancelCommand {
    pub(crate) execution: ExecutionId,
}

/// Parsed remote operation.
pub(crate) enum CommandKind {
    Discover,
    Prompt {
        text: String,
        binding: Option<BindingAlias>,
    },
    Submit {
        text: String,
        binding: Option<BindingAlias>,
    },
    Invoke(Box<InvokeCommand>),
    Events(EventsCommand),
    Cancel(CancelCommand),
}

/// One remote action with its endpoint, command, session options and deadline.
pub(crate) struct RemoteAction {
    pub(crate) endpoint: Endpoint,
    pub(crate) command: CommandKind,
    pub(crate) options: SessionOptions,
    pub(crate) offers: Vec<north_domain::ExtensionName>,
    pub(crate) timeout: Duration,
}

/// Top-level CLI action.
pub(crate) enum Action {
    Help,
    Serve(PathBuf),
    Repl(Box<north_cli::repl::ReplLaunchArgs>),
    Remote(Box<RemoteAction>),
}

pub(crate) fn valid_env(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(b'_' | b'a'..=b'z' | b'A'..=b'Z'))
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn resolve_endpoint(
    endpoint: Option<String>,
    token_env: Option<String>,
) -> Result<Endpoint, Error> {
    let origin = endpoint.ok_or(Error::Arguments)?;
    let name = token_env.ok_or(Error::Arguments)?;
    if !valid_env(&name) {
        return Err(Error::Credential);
    }
    let bearer = env::var(&name).map_err(|_| Error::Credential)?;
    if !(32..=256).contains(&bearer.len()) || !bearer.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Error::Credential);
    }
    Ok(Endpoint::new(&origin, &bearer)?)
}
