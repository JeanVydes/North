//! High-level REPL controller orchestrating config, precedence, commands, and `ReplClient`.

mod commands;
mod session_switch;

pub(super) use session_switch::{open_conversation_by_id, open_new_tab};

use super::ReplLaunchArgs;
use super::client::{ReplClient, ReplClientError, connect_and_attach};
use super::command::parse_slash_command;
use super::config::{ConfigError, load_config, resolve_config_path, resolve_theme};
use super::precedence::{EffortSpec, ModelSelector, resolve_selection};
use super::state::{
    ActiveOverlay, MessageVisibility, ReplState, SessionStatus, TranscriptEntry, TranscriptRole,
};
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Top-level error returned by the official North REPL.
#[derive(Debug, Error)]
pub enum ReplError {
    /// Configuration error.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// Remote RAEP client error.
    #[error(transparent)]
    Client(#[from] ReplClientError),
    /// Missing bearer token in configured environment variable.
    #[error("missing bearer token in environment variable '{env}'")]
    MissingCredential {
        /// Environment variable name checked.
        env: String,
    },
    /// Terminal I/O error.
    #[error("terminal I/O failed: {0}")]
    Io(#[from] std::io::Error),
}

/// Initializes [`ReplState`] from `repl.toml` and CLI flags (without touching the network).
///
/// # Errors
/// Returns [`ReplError::Config`] if configuration loading or theme resolution fails.
pub fn bootstrap_state(args: &ReplLaunchArgs) -> Result<(ReplState, PathBuf), ReplError> {
    let config_path = resolve_config_path(args.config_path.as_deref())?;
    let loaded = load_config(&config_path)?;
    let mut state = ReplState::new(loaded.config);
    if !loaded.warnings.is_empty() {
        state.toast = Some(format!(
            "ignored unknown repl.toml keys: {}",
            loaded.warnings.join(", ")
        ));
    }
    if let Some(theme) = &args.theme {
        let _ = resolve_theme(&state.config.ui, theme)?;
        state.config.ui.theme.clone_from(theme);
    }
    if args.reduced_motion {
        state.config.ui.reduced_motion = true;
    }
    if let Some(agent) = &args.agent {
        state.layers.agent_override = Some(agent.clone());
    }
    if let Some(model) = &args.model {
        state.layers.model_override = ModelSelector::parse(model, &[]);
    }
    if let Some(effort) = &args.effort {
        state.layers.effort_override = EffortSpec::parse(effort);
    }
    state.conversation.endpoint = args
        .endpoint
        .clone()
        .or_else(|| state.config.server.url.clone());
    Ok((state, config_path))
}

/// Resolves the bearer credential, preferring CLI `--token-env` and configured
/// `server.auth_env` before falling back to `server.token`.
///
/// # Errors
/// Returns a redacted diagnostic string when no usable bearer token is available.
pub fn resolve_bearer(
    args: &ReplLaunchArgs,
    server: &super::config::ServerConfig,
) -> Result<String, String> {
    resolve_bearer_with(args, server, |name| std::env::var(name).ok())
}

/// Deterministic credential resolution helper using a caller-supplied env lookup.
///
/// # Errors
/// Returns a redacted diagnostic string when no usable bearer token is available.
pub fn resolve_bearer_with<F>(
    args: &ReplLaunchArgs,
    server: &super::config::ServerConfig,
    lookup: F,
) -> Result<String, String>
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(cli_env) = &args.token_env {
        return lookup(cli_env)
            .filter(|val| !val.is_empty())
            .ok_or_else(|| format!("missing bearer token in ${cli_env}"));
    }
    let env_name = server.auth_env.as_deref().unwrap_or("NORTH_TOKEN");
    if let Some(val) = lookup(env_name).filter(|val| !val.is_empty()) {
        return Ok(val);
    }
    if let Some(fallback) = &server.token {
        return Ok(fallback.clone());
    }
    Err(format!(
        "missing bearer token (set ${env_name} or server.token in repl.toml)"
    ))
}

/// Connects `ReplClient` and hydrates catalog, conversation, and compaction state.
pub async fn connect_initial(state: &mut ReplState, args: &ReplLaunchArgs) -> Option<ReplClient> {
    let url = args
        .endpoint
        .clone()
        .or_else(|| state.config.server.url.clone());
    let Some(url) = url else {
        state.conversation.status = SessionStatus::Disconnected;
        state.toast = Some("no server URL configured (--endpoint or repl.toml)".to_owned());
        return None;
    };
    let bearer = match resolve_bearer(args, &state.config.server) {
        Ok(val) => val,
        Err(msg) => {
            state.conversation.status = SessionStatus::Error(msg);
            return None;
        }
    };
    state.conversation.status = SessionStatus::Connecting;
    let target_session =
        args.session
            .as_deref()
            .or(state.config.session.default_session.as_deref());
    let mut client = match connect_and_attach(&url, &bearer, target_session).await {
        Ok(client) => client,
        Err(ReplClientError::Denied(msg)) => {
            state.conversation.status = SessionStatus::Denied(msg.clone());
            state.overlay = ActiveOverlay::Notice {
                title: "Session Denied".to_owned(),
                message: msg,
            };
            return None;
        }
        Err(err) => {
            state.conversation.status = SessionStatus::Error(err.to_string());
            state.toast = Some(err.to_string());
            return None;
        }
    };
    let sid = client.session_id().to_owned();
    state.conversation.session_id = Some(sid.clone());
    state.conversation.endpoint = Some(url);
    state.conversation.status = SessionStatus::Connected;
    if !state.known_sessions.contains(&sid) {
        state.known_sessions.push(sid);
    }
    hydrate_session(&mut client, state, args.conversation.as_deref()).await;
    Some(client)
}

async fn hydrate_session(
    client: &mut ReplClient,
    state: &mut ReplState,
    explicit_conv: Option<&str>,
) {
    match client.fetch_catalog().await {
        Ok(catalog) => {
            if let Ok(eff) = resolve_selection(&state.layers, &catalog)
                && let Some(limit) = eff.binding.max_context
            {
                state.budget.seed_limit(limit);
            }
            state.catalog = Some(catalog);
        }
        Err(err) => state.toast = Some(format!("catalog error: {err}")),
    }
    if let Ok(convs) = client.list_conversations().await {
        state.known_conversations = convs;
    }
    let conv_id = explicit_conv
        .map(ToOwned::to_owned)
        .or_else(|| state.config.session.default_conversation.clone());
    match conv_id {
        Some(id) => {
            let _ = client.sync_conversation(state, &id, true).await;
            let title = state
                .known_conversations
                .iter()
                .find(|c| c.id == id)
                .map_or_else(|| "repl".to_owned(), |c| c.name.clone());
            state.register_initial_tab(id.clone(), title);
            if let Ok(Some(exec_id)) = client.active_execution(&id).await {
                state.execution = Some(super::state::ActiveExecutionState::new(exec_id));
            }
            state.conversation.conversation_id = Some(id);
        }
        None => match client.create_conversation("repl").await {
            Ok(id) => {
                state.register_initial_tab(id.clone(), "repl".to_owned());
                state.known_conversations.insert(
                    0,
                    super::state::ConversationSummary {
                        id: id.clone(),
                        name: "repl".to_owned(),
                    },
                );
                state.conversation.conversation_id = Some(id);
            }
            Err(err) => state.toast = Some(format!("conversation error: {err}")),
        },
    }
    if let Ok(count) = client.compaction_status().await {
        state.conversation.compactions_applied = count;
    }
    if let Ok(jobs) = client.list_shell_jobs(16).await {
        state.shell_jobs = jobs;
    }
}

/// Processes one submitted composer line (slash command or user prompt).
pub async fn handle_submit(
    client: &mut Option<ReplClient>,
    state: &mut ReplState,
    config_path: &Path,
    raw: &str,
) {
    let parsed = match parse_slash_command(raw) {
        Ok(cmd) => cmd,
        Err(err) => {
            state.toast = Some(err.to_string());
            return;
        }
    };
    if let Some(cmd) = parsed {
        commands::handle_command(client, state, config_path, cmd).await;
        return;
    }
    submit_user_prompt(client, state, raw).await;
}

async fn submit_user_prompt(client: &mut Option<ReplClient>, state: &mut ReplState, text: &str) {
    let Some(conn) = client.as_mut() else {
        state.toast = Some("not connected to a North daemon".to_owned());
        return;
    };
    let Some(conv_id) = state.conversation.conversation_id.clone() else {
        state.toast = Some("no active conversation".to_owned());
        return;
    };
    let Some(catalog) = state.catalog.as_ref() else {
        state.toast = Some("server catalog unavailable".to_owned());
        return;
    };
    let selection = match resolve_selection(&state.layers, catalog) {
        Ok(eff) => eff,
        Err(err) => {
            state.overlay = ActiveOverlay::Notice {
                title: "Cannot Send".to_owned(),
                message: err.to_string(),
            };
            return;
        }
    };
    let mut uploaded = Vec::new();
    for att in &mut state.attachments {
        match conn.upload_staged_attachment(att).await {
            Ok(hex) => uploaded.push((att.kind, att.mime, hex)),
            Err(err) => {
                state.toast = Some(format!("upload failed: {err}"));
                return;
            }
        }
    }
    state.attachments.clear();
    let delivery = state.config.session.delivery;
    match conn
        .submit_prompt(&conv_id, &selection, text, &uploaded, delivery)
        .await
    {
        Ok(receipt) => {
            state.push_entry(TranscriptEntry {
                id: format!("user-{}", state.transcript.len()),
                role: TranscriptRole::User,
                visibility: MessageVisibility::UserVisible,
                text: text.to_owned(),
                reasoning: Vec::new(),
                tool_call_ids: Vec::new(),
            });
            commands::apply_submit_receipt(state, receipt);
        }
        Err(err) => state.set_toast(format!("send failed: {err}")),
    }
}
