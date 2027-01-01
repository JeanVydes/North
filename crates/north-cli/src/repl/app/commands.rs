//! Slash-command dispatch handlers and live multi-session tab switching.

use super::session_switch::{open_conversation_by_id, open_new_tab};
use crate::repl::client::ReplClient;
use crate::repl::command::SlashCommand;
use crate::repl::config::{resolve_theme, save_config};
use crate::repl::input::toggle_latest_diff;
use crate::repl::precedence::{EffortSpec, ModelSelector, resolve_selection};
use crate::repl::state::{
    ActiveExecutionState, ActiveOverlay, CompactionNotice, MessageVisibility, ReplState,
    TranscriptEntry, TranscriptRole, stage_attachment,
};
use std::io::Read;
use std::path::Path;

fn seeded_limit(state: &ReplState) -> Option<u64> {
    state
        .catalog
        .as_ref()
        .and_then(|cat| resolve_selection(&state.layers, cat).ok())
        .and_then(|eff| eff.binding.max_context)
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
        SlashCommand::Clear => state.clear_local_viewport(),
        SlashCommand::Attach(raw_path) => attach_file(state, &raw_path),
        SlashCommand::SessionsModal => {
            if let Some(conn) = client.as_mut()
                && let Ok(convs) = conn.list_conversations().await
            {
                state.known_conversations = convs;
            }
            state.overlay = ActiveOverlay::Sessions {
                query: String::new(),
                selected: 0,
            };
        }
        SlashCommand::Copy => {
            if let Some(text) = state.latest_assistant_text() {
                state.pending_copy = Some(text.to_owned());
                state.set_toast("copied latest response to clipboard");
            } else {
                state.set_toast("no assistant response to copy");
            }
        }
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
                match save_config(config_path, &state.config) {
                    Ok(()) => state.set_toast(format!("theme switched to {name}")),
                    Err(err) => {
                        state.set_toast(format!("theme set to {name} (save failed: {err})"));
                    }
                }
            }
            Err(err) => state.set_toast(err.to_string()),
        },
        SlashCommand::AgentShow => {
            state.set_toast(format!("agent override: {:?}", state.layers.agent_override));
        }
        SlashCommand::AgentSet(agent) => {
            if let Some(cat) = state.catalog.as_ref()
                && !cat.session_policy.allows(&agent)
            {
                state.set_toast(format!(
                    "agent '{agent}' is not permitted by session policy"
                ));
            } else {
                state.layers.agent_override = Some(agent.clone());
                if let Some(limit) = seeded_limit(state) {
                    state.budget.seed_limit(limit);
                }
                state.set_toast(format!("agent set to {agent}"));
            }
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
            match ModelSelector::parse(&raw, bindings) {
                Some(sel) => {
                    state.set_toast(format!("model set to {}", sel.display()));
                    state.layers.model_override = Some(sel);
                    if let Some(limit) = seeded_limit(state) {
                        state.budget.seed_limit(limit);
                    }
                }
                None => state.set_toast(format!("invalid model selector '{raw}'")),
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
            match save_config(config_path, &state.config) {
                Ok(()) => state.set_toast(format!("delivery mode set to {}", policy.as_str())),
                Err(err) => state.set_toast(format!(
                    "delivery mode set to {} (save failed: {err})",
                    policy.as_str()
                )),
            }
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
        SlashCommand::SessionSwitch(target) => {
            open_conversation_by_id(client, state, &target).await;
        }
        SlashCommand::Compact => run_compact(client, state).await,
        SlashCommand::JobsList => super::jobs::handle_list_jobs(client, state).await,
        SlashCommand::JobInspect(id) => super::jobs::handle_inspect_job(client, state, &id).await,
        SlashCommand::JobWait { id, timeout_ms } => {
            super::jobs::handle_wait_job(client, state, &id, timeout_ms).await;
        }
        SlashCommand::JobKill(id) => super::jobs::handle_kill_job(client, state, &id).await,
        SlashCommand::JobDetach(id) => super::jobs::handle_detach_job(client, state, &id).await,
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
                "applied" => {
                    state.conversation.compactions_applied =
                        state.conversation.compactions_applied.saturating_add(1);
                    CompactionNotice::Applied {
                        detail: res.status.clone(),
                    }
                }
                _ => CompactionNotice::Prepared {
                    detail: res.status.clone(),
                },
            };
            state.conversation.last_compaction = Some(notice);
            state.push_local_notice(TranscriptEntry {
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

fn attach_file(state: &mut ReplState, raw_path: &str) {
    let path = Path::new(raw_path);
    let meta = match std::fs::metadata(path) {
        Ok(m) if m.is_file() => m,
        Ok(_) => {
            state.set_toast(format!("not a regular file: {raw_path}"));
            return;
        }
        Err(err) => {
            state.set_toast(format!("cannot read {raw_path}: {err}"));
            return;
        }
    };
    let mut header = [0u8; 4096];
    let n = match std::fs::File::open(path).and_then(|mut f| f.read(&mut header)) {
        Ok(n) => n,
        Err(err) => {
            state.set_toast(format!("cannot open {raw_path}: {err}"));
            return;
        }
    };
    let active_binding = state
        .catalog
        .as_ref()
        .and_then(|c| resolve_selection(&state.layers, c).ok())
        .map(|eff| eff.binding);
    let header_slice = header.get(..n).unwrap_or(&[]);
    match stage_attachment(
        path,
        header_slice,
        meta.len(),
        state.draft.attachments().len(),
        active_binding.as_ref(),
    ) {
        Ok(item) => {
            let mime = item.mime;
            let bytes = item.bytes;
            state.composer_insert_attachment(item);
            state.set_toast(format!("staged {raw_path} ({mime}, {bytes} B)"));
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
