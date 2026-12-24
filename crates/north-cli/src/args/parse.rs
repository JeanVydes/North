//! Parsing and command construction for the headless North CLI.

use super::cli::{Cli, CommonArgs, RootCommand, ServiceSubcommand};
use super::{
    Action, CancelCommand, CommandKind, DEFAULT_TIMEOUT_SECONDS, EventsCommand, InvokeCommand,
    RemoteAction, ResourceSpec, STREAM_TIMEOUT_SECONDS, SessionOptions, SessionSelection,
    resolve_endpoint,
};
use crate::{Error, MAX_PROMPT_BYTES};
use clap::Parser;
use north_domain::{
    AgentId, AttachAccess, AttachmentId, ExecutionId, ExtensionName, ExtensionResourceRef,
    MessageId, OperationContractId, ResourceId, Sequence, SessionId, StreamId, StreamPosition,
};
use north_selection::BindingAlias;
use std::ffi::OsString;
use std::str::FromStr;
use std::time::Duration;

pub(crate) fn parse(args: impl Iterator<Item = OsString>) -> Result<Action, Error> {
    let mut tokens = vec![OsString::from("north")];
    tokens.extend(args);
    if tokens.len() > 64 {
        return Err(Error::Arguments);
    }
    let cli = match Cli::try_parse_from(tokens) {
        Ok(cli) => cli,
        Err(error)
            if matches!(
                error.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            ) =>
        {
            return Ok(Action::Help);
        }
        Err(_) => return Err(Error::Arguments),
    };
    let CommonArgs {
        endpoint,
        token_env,
        timeout_seconds,
        session,
        agent,
        service,
        access,
        offers,
        print_session,
        keep_session,
    } = cli.common;
    if let RootCommand::Service { command } = cli.command {
        if endpoint.is_some()
            || token_env.is_some()
            || timeout_seconds.is_some()
            || session.is_some()
            || agent.is_some()
            || service
            || access.is_some()
            || !offers.is_empty()
            || print_session
            || keep_session
        {
            return Err(Error::Arguments);
        }
        let ServiceSubcommand::Run { config } = command;
        if config.as_os_str().is_empty() {
            return Err(Error::Arguments);
        }
        return Ok(Action::Serve(config));
    }
    let option_values = (session, agent, service, access, print_session, keep_session);
    let options = session_options(option_values)?;
    let (command, timeout) = remote_command(cli.command, timeout_seconds)?;
    let mut parsed_offers = std::collections::BTreeSet::new();
    for name in offers {
        parsed_offers.insert(ExtensionName::from_str(&name).map_err(|_| Error::Arguments)?);
    }
    let session_unused = !matches!(options.selection, SessionSelection::New)
        || options.access.is_some()
        || options.print_session
        || options.keep_session;
    if matches!(command, CommandKind::Discover) && session_unused {
        return Err(Error::Arguments);
    }
    let after_without_session = match &command {
        CommandKind::Invoke(command) => command.after.is_some(),
        CommandKind::Events(command) => command.after.is_some(),
        _ => false,
    };
    if after_without_session && !matches!(options.selection, SessionSelection::Existing(_)) {
        return Err(Error::Arguments);
    }
    // Direct text inference is a service-session primitive. An explicit
    // agent session would otherwise look like it runs the configured agent
    // while the daemon only has the stock text service; agent behavior is
    // reached through the Agent Loop operation instead.
    if matches!(
        command,
        CommandKind::Prompt { .. } | CommandKind::Submit { .. }
    ) && matches!(options.selection, SessionSelection::Agent(_))
    {
        return Err(Error::Arguments);
    }
    let endpoint = resolve_endpoint(endpoint, token_env)?;
    Ok(Action::Remote(Box::new(RemoteAction {
        endpoint,
        command,
        options,
        offers: parsed_offers.into_iter().collect(),
        timeout,
    })))
}

fn session_options(
    (session, agent, service, access, print_session, keep_session): (
        Option<String>,
        Option<String>,
        bool,
        Option<String>,
        bool,
        bool,
    ),
) -> Result<SessionOptions, Error> {
    let session = session
        .map(|value| SessionId::from_str(&value).map_err(|_| Error::Arguments))
        .transpose()?;
    let agent = agent
        .map(|value| AgentId::from_str(&value).map_err(|_| Error::Arguments))
        .transpose()?;
    if (session.is_some() && (agent.is_some() || service)) || (agent.is_some() && service) {
        return Err(Error::Arguments);
    }
    let access = access.map(|value| access_spec(&value)).transpose()?;
    if session.is_none() && access.is_some() {
        return Err(Error::Arguments);
    }
    let selection = if let Some(session) = session {
        SessionSelection::Existing(session)
    } else if service {
        SessionSelection::Service
    } else if let Some(agent) = agent {
        SessionSelection::Agent(agent)
    } else {
        SessionSelection::New
    };
    Ok(SessionOptions {
        selection,
        access,
        print_session,
        keep_session,
    })
}

fn access_spec(raw: &str) -> Result<AttachAccess, Error> {
    match raw {
        "controller" | "acquire-controller" => Ok(AttachAccess::AcquireController),
        "observe" => Ok(AttachAccess::Observe),
        other => {
            let id = other.strip_prefix("replace:").ok_or(Error::Arguments)?;
            Ok(AttachAccess::ReplaceController {
                expected: AttachmentId::from_str(id).map_err(|_| Error::Arguments)?,
            })
        }
    }
}

fn remote_command(
    command: RootCommand,
    timeout_seconds: Option<u64>,
) -> Result<(CommandKind, Duration), Error> {
    let default_timeout = match &command {
        RootCommand::Events { .. } | RootCommand::Invoke { follow: true, .. } => {
            STREAM_TIMEOUT_SECONDS
        }
        _ => DEFAULT_TIMEOUT_SECONDS,
    };
    let timeout = timeout_ms(timeout_seconds, default_timeout)?;
    let command = match command {
        RootCommand::Discover => CommandKind::Discover,
        RootCommand::Prompt { binding, text } => {
            let binding = binding
                .map(|alias| alias.parse::<BindingAlias>().map_err(|_| Error::Prompt))
                .transpose()?;
            CommandKind::Prompt {
                text: prompt_text(&text)?.to_owned(),
                binding,
            }
        }
        RootCommand::Submit { binding, text } => {
            let binding = binding
                .map(|alias| alias.parse::<BindingAlias>().map_err(|_| Error::Prompt))
                .transpose()?;
            CommandKind::Submit {
                text: prompt_text(&text)?.to_owned(),
                binding,
            }
        }
        RootCommand::Invoke {
            resource,
            follow,
            after,
            name,
            version,
            json,
        } => {
            let contract = OperationContractId {
                name: name.parse().map_err(|_| Error::Arguments)?,
                version: version.parse().map_err(|_| Error::Arguments)?,
            };
            if json.is_empty() || json.len() > MAX_PROMPT_BYTES {
                return Err(Error::Arguments);
            }
            CommandKind::Invoke(Box::new(InvokeCommand {
                contract,
                input: json,
                resource: resource_spec(&resource)?,
                follow,
                after: stream_position(after)?,
            }))
        }
        RootCommand::Events {
            after,
            count,
            execution,
        } => {
            if count == Some(0) {
                return Err(Error::Arguments);
            }
            let execution = execution
                .map(|value| ExecutionId::from_str(&value).map_err(|_| Error::Arguments))
                .transpose()?;
            CommandKind::Events(EventsCommand {
                after: stream_position(after)?,
                count,
                execution,
            })
        }
        RootCommand::Cancel { execution } => CommandKind::Cancel(CancelCommand {
            execution: ExecutionId::from_str(&execution).map_err(|_| Error::Arguments)?,
        }),
        RootCommand::Service { .. } => return Err(Error::Arguments),
    };
    Ok((command, timeout))
}

fn timeout_ms(configured: Option<u64>, default: u64) -> Result<Duration, Error> {
    let seconds = configured.unwrap_or(default);
    if seconds == 0 || seconds > 86_400 {
        return Err(Error::Arguments);
    }
    Ok(Duration::from_secs(seconds))
}

fn prompt_text(input: &str) -> Result<&str, Error> {
    if input.trim().is_empty() || input.len() > MAX_PROMPT_BYTES {
        return Err(Error::Prompt);
    }
    Ok(input)
}

fn stream_position(raw: Option<String>) -> Result<Option<StreamPosition>, Error> {
    raw.map(|value| {
        let (stream, sequence) = value.split_once(':').ok_or(Error::Arguments)?;
        let stream = StreamId::from_str(stream).map_err(|_| Error::Arguments)?;
        let sequence = sequence.parse::<u64>().map_err(|_| Error::Arguments)?;
        if sequence == 0 {
            return Err(Error::Arguments);
        }
        Ok(StreamPosition {
            stream,
            sequence: Sequence::new(sequence).ok_or(Error::Arguments)?,
        })
    })
    .transpose()
}

fn resource_spec(raw: &str) -> Result<ResourceSpec, Error> {
    if raw == "session" {
        return Ok(ResourceSpec::Session);
    }
    if raw == "server" {
        return Ok(ResourceSpec::Server);
    }
    if let Some(id) = raw.strip_prefix("agent:") {
        return Ok(ResourceSpec::Agent(
            AgentId::from_str(id).map_err(|_| Error::Arguments)?,
        ));
    }
    if let Some(id) = raw.strip_prefix("execution:") {
        return Ok(ResourceSpec::Execution(
            ExecutionId::from_str(id).map_err(|_| Error::Arguments)?,
        ));
    }
    if let Some(id) = raw.strip_prefix("message:") {
        return Ok(ResourceSpec::Message(
            MessageId::from_str(id).map_err(|_| Error::Arguments)?,
        ));
    }
    if let Some(rest) = raw.strip_prefix("extension:") {
        let (kind, id) = rest.split_once(':').ok_or(Error::Arguments)?;
        return Ok(ResourceSpec::Extension(ExtensionResourceRef {
            kind: ExtensionName::from_str(kind).map_err(|_| Error::Arguments)?,
            id: ResourceId::from_str(id).map_err(|_| Error::Arguments)?,
        }));
    }
    Err(Error::Arguments)
}
