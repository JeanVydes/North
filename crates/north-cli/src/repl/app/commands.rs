//! Slash-command dispatch handlers and live multi-session tab switching.

use crate::repl::client::ReplClient;
use crate::repl::command::SlashCommand;
use crate::repl::config::{resolve_theme, save_config};
use crate::repl::input::toggle_latest_diff;
use crate::repl::precedence::{EffortSpec, ModelSelector, resolve_selection};
use crate::repl::state::{
    ActiveExecutionState, ActiveOverlay, CompactionNotice, ConversationSummary, MessageVisibility,
    ReplState, TranscriptEntry, TranscriptRole,
};
use std::path::Path;

fn seeded_limit(state: &ReplState) -> Option<u64> {
    state
        .catalog
        .as_ref()
        .and_then(|cat| resolve_selection(&state.layers, cat).ok())
        .and_then(|eff| eff.binding.max_context)
}

/// Creates a brand-new conversation and opens it in a dedicated tab without
/// replacing or interrupting any existing tab.
pub(in crate::repl) async fn open_new_tab(client: &mut Option<ReplClient>, state: &mut ReplState) {
    let Some(conn) = client.as_mut() else {
        state.set_toast("not connected");
        return;
    };
    let limit = seeded_limit(state);
    match conn.create_conversation("repl").await {
        Ok(id) => {
            let short = id.get(..8).unwrap_or(&id).to_owned();
            let (idx, _) = state.open_or_focus_tab(id.clone(), "repl".to_owned(), limit);
            if !state.known_conversations.iter().any(|c| c.id == id) {
                state.known_conversations.insert(
                    0,
                    ConversationSummary {
                        id,
                        name: "repl".to_owned(),
                    },
                );
            }
            state.set_toast(format!("opened tab {} ({short})", idx.saturating_add(1)));
        }
        Err(err) => state.set_toast(err.to_string()),
    }
}

/// Switches to an existing persisted conversation (opening a new tab if not
/// already mounted), restores its canonical history, and reattaches any
/// in-flight host execution.
async fn switch_conversation(client: &mut Option<ReplClient>, state: &mut ReplState, target: &str) {
    let Some(conn) = client.as_mut() else {
        state.set_toast("not connected");
        return;
    };
    if let Ok(convs) = conn.list_conversations().await {
        state.known_conversations = convs;
    }
    let needle = target.trim();
    let matched = state
        .known_conversations
        .iter()
        .find(|c| c.id == needle)
        .or_else(|| {
            let mut prefixes = state
                .known_conversations
                .iter()
                .filter(|c| c.id.starts_with(needle));
            let first = prefixes.next()?;
            prefixes.next().is_none().then_some(first)
        })
        .cloned();
    let (conv_id, title) = match matched {
        Some(summary) => (summary.id, summary.name),
        None => (needle.to_owned(), "repl".to_owned()),
    };
    let short = conv_id.get(..8).unwrap_or(&conv_id).to_owned();
    let limit = seeded_limit(state);
    let (idx, created) = state.open_or_focus_tab(conv_id.clone(), title, limit);
    if created {
        if let Err(err) = conn.sync_conversation(state, &conv_id, true).await {
            state.set_toast(format!("could not load {short}: {err}"));
            return;
        }
        if let Ok(Some(exec_id)) = conn.active_execution(&conv_id).await {
            state.execution = Some(ActiveExecutionState::new(exec_id));
        }
    }
    state.set_toast(format!(
        "switched to tab {} ({short})",
        idx.saturating_add(1)
    ));
}

#[allow(
    clippy::too_many_lines,
    reason = "exhaustive slash-command dispatch handler"
)]
pub(super) async fn handle_command(
    client: &mut Option<ReplClient>,
    state: &mut ReplState,
    config_path: &Path,
    cmd: SlashCommand,
) {
    match cmd {
        SlashCommand::Help => state.overlay = ActiveOverlay::Help,
        SlashCommand::Exit => state.should_exit = true,
        SlashCommand::Clear => state.transcript.clear(),
        SlashCommand::Diff { close } => {
            if close {
                state.overlay = ActiveOverlay::None;
            } else {
                toggle_latest_diff(state);
            }
        }
        SlashCommand::ThemeShow => {
            state.set_toast(format!("active theme: {}", state.config.ui.theme));
        }
        SlashCommand::ThemeSet(name) => match resolve_theme(&state.config.ui, &name) {
            Ok(_) => {
                state.config.ui.theme.clone_from(&name);
                let _ = save_config(config_path, &state.config);
                state.set_toast(format!("theme switched to {name}"));
            }
            Err(err) => state.set_toast(err.to_string()),
        },
        SlashCommand::AgentShow => {
            state.set_toast(format!("agent override: {:?}", state.layers.agent_override));
        }
        SlashCommand::AgentSet(agent) => {
            state.layers.agent_override = Some(agent.clone());
            state.set_toast(format!("agent set to {agent}"));
        }
        SlashCommand::ModelShow => {
            let label = state
                .layers
                .model_override
                .as_ref()
                .map_or_else(|| "default".to_owned(), ModelSelector::display);
            state.set_toast(format!("model override: {label}"));
        }
        SlashCommand::ModelSet(raw) => {
            let bindings = state
                .catalog
                .as_ref()
                .map_or(&[][..], |c| c.bindings.as_slice());
            if let Some(sel) = ModelSelector::parse(&raw, bindings) {
                state.set_toast(format!("model set to {}", sel.display()));
                state.layers.model_override = Some(sel);
                if let Some(limit) = seeded_limit(state) {
                    state.budget.seed_limit(limit);
                }
            }
        }
        SlashCommand::EffortShow => {
            let label = state
                .layers
                .effort_override
                .as_ref()
                .map_or_else(|| "auto".to_owned(), EffortSpec::display);
            state.set_toast(format!("effort override: {label}"));
        }
        SlashCommand::EffortSet(raw) => match EffortSpec::parse(&raw) {
            Some(spec) => {
                state.set_toast(format!("effort set to {}", spec.display()));
                state.layers.effort_override = Some(spec);
            }
            None => state.set_toast(format!("invalid effort '{raw}'")),
        },
        SlashCommand::DeliveryShow => {
            state.set_toast(format!(
                "delivery mode: {}",
                state.config.session.delivery.as_str()
            ));
        }
        SlashCommand::DeliverySet(policy) => {
            state.config.session.delivery = policy;
            let _ = save_config(config_path, &state.config);
            state.set_toast(format!("delivery mode set to {}", policy.as_str()));
        }
        SlashCommand::SessionShow => {
            if let Some(conn) = client.as_mut()
                && let Ok(convs) = conn.list_conversations().await
            {
                state.known_conversations = convs;
            }
            let total = state.known_conversations.len();
            state.set_toast(format!(
                "tab {}/{} · {total} saved conversations · type /session <id> or /session new",
                state.active_tab.saturating_add(1),
                state.tabs.len().max(1),
            ));
        }
        SlashCommand::SessionNew => open_new_tab(client, state).await,
        SlashCommand::SessionSwitch(target) => switch_conversation(client, state, &target).await,
        SlashCommand::Compact => run_compact(client, state).await,
    }
}

async fn run_compact(client: &mut Option<ReplClient>, state: &mut ReplState) {
    let (Some(conn), Some(conv_id)) = (client.as_mut(), state.conversation.conversation_id.clone())
    else {
        state.set_toast("no active conversation");
        return;
    };
    match conn.compact_conversation(&conv_id).await {
        Ok(res) => {
            let notice = match res.status.as_str() {
                "applied" => CompactionNotice::Applied {
                    detail: res.status.clone(),
                },
                _ => CompactionNotice::Prepared {
                    detail: res.status.clone(),
                },
            };
            state.conversation.last_compaction = Some(notice);
            state.push_entry(TranscriptEntry {
                id: format!("compact-{}", state.transcript.len()),
                role: TranscriptRole::System,
                visibility: MessageVisibility::UserVisible,
                text: format!("compaction: {}", res.status),
                reasoning: Vec::new(),
                tool_call_ids: Vec::new(),
            });
        }
        Err(err) => state.set_toast(err.to_string()),
    }
}

pub(super) fn apply_submit_receipt(
    state: &mut ReplState,
    receipt: crate::repl::client::SubmitReceipt,
) {
    match receipt.disposition.as_str() {
        "steered" => {
            if state.execution.is_none()
                && let Some(id) = receipt.execution
            {
                state.execution = Some(ActiveExecutionState::new(id));
            }
            state.set_toast("steered into active turn");
        }
        "queued" => {
            state.set_toast("queued for next turn");
        }
        "interrupting" => {
            if let Some(prev) = state.execution.take()
                && (!prev.text.is_empty() || !prev.reasoning.is_empty())
            {
                state.push_entry(TranscriptEntry {
                    id: prev.execution_id,
                    role: TranscriptRole::Assistant,
                    visibility: MessageVisibility::UserVisible,
                    text: prev.text,
                    reasoning: prev.reasoning,
                    tool_call_ids: Vec::new(),
                });
            }
            if let Some(id) = receipt.execution {
                state.execution = Some(ActiveExecutionState::new(id));
            }
            state.set_toast("interrupting active turn");
        }
        _ => {
            if let Some(id) = receipt.execution {
                state.execution = Some(ActiveExecutionState::new(id));
            }
        }
    }
}
