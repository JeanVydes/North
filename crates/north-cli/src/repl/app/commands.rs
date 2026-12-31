//! Slash-command dispatch handlers for the REPL controller.

use crate::repl::client::ReplClient;
use crate::repl::command::SlashCommand;
use crate::repl::config::{resolve_theme, save_config};
use crate::repl::input::toggle_latest_diff;
use crate::repl::precedence::{EffortSpec, ModelSelector};
use crate::repl::state::{
    ActiveOverlay, CompactionNotice, MessageVisibility, ReplState, TranscriptEntry, TranscriptRole,
};
use std::path::Path;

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
            state.toast = Some(format!("active theme: {}", state.config.ui.theme));
        }
        SlashCommand::ThemeSet(name) => match resolve_theme(&state.config.ui, &name) {
            Ok(_) => {
                state.config.ui.theme.clone_from(&name);
                let _ = save_config(config_path, &state.config);
                state.toast = Some(format!("theme switched to {name}"));
            }
            Err(err) => state.toast = Some(err.to_string()),
        },
        SlashCommand::AgentShow => {
            state.toast = Some(format!("agent override: {:?}", state.layers.agent_override));
        }
        SlashCommand::AgentSet(agent) => {
            state.layers.agent_override = Some(agent.clone());
            state.toast = Some(format!("agent set to {agent}"));
        }
        SlashCommand::ModelShow => {
            let label = state
                .layers
                .model_override
                .as_ref()
                .map_or_else(|| "default".to_owned(), ModelSelector::display);
            state.toast = Some(format!("model override: {label}"));
        }
        SlashCommand::ModelSet(raw) => {
            let bindings = state
                .catalog
                .as_ref()
                .map_or(&[][..], |c| c.bindings.as_slice());
            if let Some(sel) = ModelSelector::parse(&raw, bindings) {
                state.toast = Some(format!("model set to {}", sel.display()));
                state.layers.model_override = Some(sel);
                if let Some(cat) = state.catalog.as_ref()
                    && let Ok(eff) = crate::repl::precedence::resolve_selection(&state.layers, cat)
                    && let Some(limit) = eff.binding.max_context
                {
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
            state.toast = Some(format!("effort override: {label}"));
        }
        SlashCommand::EffortSet(raw) => match EffortSpec::parse(&raw) {
            Some(spec) => {
                state.toast = Some(format!("effort set to {}", spec.display()));
                state.layers.effort_override = Some(spec);
            }
            None => state.toast = Some(format!("invalid effort '{raw}'")),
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
            state.toast = Some(format!(
                "session:{:?} conv:{:?}",
                state.conversation.session_id, state.conversation.conversation_id
            ));
        }
        SlashCommand::SessionNew => {
            let Some(conn) = client.as_mut() else {
                state.toast = Some("not connected".to_owned());
                return;
            };
            match conn.create_conversation("repl").await {
                Ok(id) => {
                    state.conversation.conversation_id = Some(id.clone());
                    state.transcript.clear();
                    state.tools.clear();
                    state.toast = Some(format!("new conversation {id}"));
                }
                Err(err) => state.toast = Some(err.to_string()),
            }
        }
        SlashCommand::SessionSwitch(target) => {
            state.toast = Some(format!(
                "restart with --session {target} to switch sessions"
            ));
        }
        SlashCommand::Compact => run_compact(client, state).await,
    }
}

async fn run_compact(client: &mut Option<ReplClient>, state: &mut ReplState) {
    let (Some(conn), Some(conv_id)) = (client.as_mut(), state.conversation.conversation_id.clone())
    else {
        state.toast = Some("no active conversation".to_owned());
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
        Err(err) => state.toast = Some(err.to_string()),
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
                state.execution = Some(crate::repl::state::ActiveExecutionState::new(id));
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
                state.execution = Some(crate::repl::state::ActiveExecutionState::new(id));
            }
            state.set_toast("interrupting active turn");
        }
        _ => {
            if let Some(id) = receipt.execution {
                state.execution = Some(crate::repl::state::ActiveExecutionState::new(id));
            }
        }
    }
}
