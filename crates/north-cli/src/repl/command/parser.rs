//! Strict parser for the official REPL slash commands.

use thiserror::Error;

/// Parsed slash command executed by the REPL controller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlashCommand {
    /// Display the active session/conversation info.
    SessionShow,
    /// Create a fresh conversation in the active session.
    SessionNew,
    /// Attach/switch to an explicit session ID.
    SessionSwitch(String),
    /// Open the interactive persisted-session switcher modal.
    SessionsModal,
    /// Copy the latest assistant response via OSC 52.
    Copy,
    /// Show the effective agent.
    AgentShow,
    /// Override the effective agent.
    AgentSet(String),
    /// Show the effective model.
    ModelShow,
    /// Override the effective model (`alias`, `provider::model`, or `provider/model`).
    ModelSet(String),
    /// Show the effective reasoning effort.
    EffortShow,
    /// Override the effective reasoning effort.
    EffortSet(String),
    /// Show the active streaming delivery policy.
    DeliveryShow,
    /// Set and persist the streaming delivery policy (`steer`, `queue`, `interrupt`).
    DeliverySet(crate::repl::config::StreamingDeliveryPolicy),
    /// Invoke `north.compaction.compact@0.1.0`.
    Compact,
    /// Stage a multimodal attachment for the next prompt.
    Attach(String),
    /// Toggle or close the diff overlay.
    Diff {
        /// Whether to close instead of toggle/open.
        close: bool,
    },
    /// Show the active theme.
    ThemeShow,
    /// Switch the active theme.
    ThemeSet(String),
    /// Clear the local display viewport without mutating server history.
    Clear,
    /// List authorized jobs in the active session via `north.jobs.query`.
    JobsList,
    /// Inspect one authorized job and preview its output.
    JobInspect(String),
    /// Wait for a job to settle (with optional timeout in ms).
    JobWait {
        /// Target job ID or unique prefix.
        id: String,
        /// Optional bounded wait duration in milliseconds.
        timeout_ms: Option<u64>,
    },
    /// Cancel a running job via `north.jobs.control`.
    JobKill(String),
    /// Detach a running foreground job into background mode.
    JobDetach(String),
    /// Show help overlay.
    Help,
    /// Exit the REPL cleanly.
    Exit,
}

/// Errors reported when parsing a slash command.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum CommandParseError {
    /// Explicitly unsupported command (`/fork` or `/rewind`).
    #[error("command '{command}' is not supported by the official North REPL")]
    Unsupported {
        /// Rejected command token.
        command: String,
    },
    /// Unrecognized slash command.
    #[error("unknown command '{command}'; run /help for available commands")]
    Unknown {
        /// Unrecognized command token.
        command: String,
    },
    /// Extra or invalid arguments supplied to a command.
    #[error("invalid arguments for '{command}': {reason}")]
    InvalidArgs {
        /// Command token.
        command: String,
        /// Human-readable reason.
        reason: &'static str,
    },
}

/// Parses `input` as a slash command when it begins with `/`.
///
/// Returns `Ok(None)` when `input` does not start with `/` (ordinary user prompt).
///
/// # Errors
/// Returns [`CommandParseError`] for unknown, unsupported (`/fork`, `/rewind`),
/// or malformed slash commands.
#[allow(
    clippy::too_many_lines,
    reason = "exhaustive slash-command grammar parser"
)]
pub fn parse_slash_command(input: &str) -> Result<Option<SlashCommand>, CommandParseError> {
    let trimmed = input.trim();
    if !trimmed.starts_with('/') {
        return Ok(None);
    }
    let (cmd, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((head, tail)) => (head, tail.trim()),
        None => (trimmed, ""),
    };
    let lower = cmd.to_ascii_lowercase();
    let parsed = match lower.as_str() {
        "/fork" | "/rewind" => {
            return Err(CommandParseError::Unsupported { command: lower });
        }
        "/sessions" => no_args(&lower, rest, SlashCommand::SessionsModal)?,
        "/copy" => no_args(&lower, rest, SlashCommand::Copy)?,
        "/session" => match rest {
            "" => SlashCommand::SessionShow,
            "new" => SlashCommand::SessionNew,
            id if !id.chars().any(char::is_whitespace) => {
                SlashCommand::SessionSwitch(id.to_owned())
            }
            _ => {
                return Err(CommandParseError::InvalidArgs {
                    command: lower,
                    reason: "expected no args, 'new', or a single session id",
                });
            }
        },
        "/agent" => {
            if rest.is_empty() {
                SlashCommand::AgentShow
            } else if !rest.chars().any(char::is_whitespace) {
                SlashCommand::AgentSet(rest.to_owned())
            } else {
                return Err(CommandParseError::InvalidArgs {
                    command: lower,
                    reason: "expected a single agent identifier",
                });
            }
        }
        "/model" => {
            if rest.is_empty() {
                SlashCommand::ModelShow
            } else if !rest.chars().any(char::is_whitespace) {
                SlashCommand::ModelSet(rest.to_owned())
            } else {
                return Err(CommandParseError::InvalidArgs {
                    command: lower,
                    reason: "expected a single model alias or provider/model selector",
                });
            }
        }
        "/effort" => {
            if rest.is_empty() {
                SlashCommand::EffortShow
            } else if !rest.chars().any(char::is_whitespace) {
                SlashCommand::EffortSet(rest.to_owned())
            } else {
                return Err(CommandParseError::InvalidArgs {
                    command: lower,
                    reason: "expected auto, off, effort level, or budget:<N>",
                });
            }
        }
        "/delivery" => {
            if rest.is_empty() {
                SlashCommand::DeliveryShow
            } else if let Some(policy) = crate::repl::config::StreamingDeliveryPolicy::parse(rest) {
                SlashCommand::DeliverySet(policy)
            } else {
                return Err(CommandParseError::InvalidArgs {
                    command: lower,
                    reason: "expected steer, queue, or interrupt",
                });
            }
        }
        "/compact" => no_args(&lower, rest, SlashCommand::Compact)?,
        "/attach" => {
            if rest.is_empty() {
                return Err(CommandParseError::InvalidArgs {
                    command: lower,
                    reason: "expected a file path",
                });
            }
            SlashCommand::Attach(rest.to_owned())
        }
        "/diff" => match rest {
            "" | "latest" => SlashCommand::Diff { close: false },
            "close" => SlashCommand::Diff { close: true },
            _ => {
                return Err(CommandParseError::InvalidArgs {
                    command: lower,
                    reason: "expected no args, 'latest', or 'close'",
                });
            }
        },
        "/theme" => {
            if rest.is_empty() {
                SlashCommand::ThemeShow
            } else if !rest.chars().any(char::is_whitespace) {
                SlashCommand::ThemeSet(rest.to_owned())
            } else {
                return Err(CommandParseError::InvalidArgs {
                    command: lower,
                    reason: "expected a single theme name",
                });
            }
        }
        "/clear" => no_args(&lower, rest, SlashCommand::Clear)?,
        "/jobs" => no_args(&lower, rest, SlashCommand::JobsList)?,
        "/job" => single_arg(&lower, rest, "expected a job id").map(SlashCommand::JobInspect)?,
        "/kill" => single_arg(&lower, rest, "expected a job id").map(SlashCommand::JobKill)?,
        "/bg" => single_arg(&lower, rest, "expected a job id").map(SlashCommand::JobDetach)?,
        "/fg" | "/wait" => parse_wait(&lower, rest)?,
        "/help" => no_args(&lower, rest, SlashCommand::Help)?,
        "/exit" | "/quit" => no_args(&lower, rest, SlashCommand::Exit)?,
        _ => return Err(CommandParseError::Unknown { command: lower }),
    };
    Ok(Some(parsed))
}

fn no_args(cmd: &str, rest: &str, value: SlashCommand) -> Result<SlashCommand, CommandParseError> {
    if rest.is_empty() {
        Ok(value)
    } else {
        Err(CommandParseError::InvalidArgs {
            command: cmd.to_owned(),
            reason: "this command takes no arguments",
        })
    }
}

fn single_arg(cmd: &str, rest: &str, reason: &'static str) -> Result<String, CommandParseError> {
    if !rest.is_empty() && !rest.chars().any(char::is_whitespace) {
        Ok(rest.to_owned())
    } else {
        Err(CommandParseError::InvalidArgs {
            command: cmd.to_owned(),
            reason,
        })
    }
}

fn parse_wait(cmd: &str, rest: &str) -> Result<SlashCommand, CommandParseError> {
    let mut parts = rest.split_whitespace();
    let Some(id) = parts.next() else {
        return Err(CommandParseError::InvalidArgs {
            command: cmd.to_owned(),
            reason: "expected a job id and optional timeout_ms",
        });
    };
    let timeout_ms = match parts.next() {
        None => None,
        Some(raw) => Some(
            raw.parse::<u64>()
                .map_err(|_| CommandParseError::InvalidArgs {
                    command: cmd.to_owned(),
                    reason: "timeout_ms must be an unsigned integer",
                })?,
        ),
    };
    if parts.next().is_some() {
        return Err(CommandParseError::InvalidArgs {
            command: cmd.to_owned(),
            reason: "expected at most two arguments",
        });
    }
    Ok(SlashCommand::JobWait {
        id: id.to_owned(),
        timeout_ms,
    })
}
