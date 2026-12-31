//! Concurrent multi-tab execution observation and idle detached-job polling.

use crate::repl::client::{ReplClient, ReplClientError, apply_observe_page};
use crate::repl::state::{ActiveExecutionState, ReplState};

const MAX_OBSERVE_ERRORS: u8 = 5;

/// Polls active execution observations across ALL open tabs (focused + background).
///
/// Background tabs that receive new output or finish are marked `unread = true`
/// without disrupting the currently focused tab's transcript or draft.
pub(super) async fn poll_all_executions(
    client: &mut Option<ReplClient>,
    state: &mut ReplState,
    observe_errors: &mut u8,
) -> bool {
    let mut dirty = false;
    if state.execution.is_some() && poll_active_slot(client, state, observe_errors, false).await {
        dirty = true;
    }

    let bg_indices: Vec<usize> = state
        .tabs
        .iter()
        .enumerate()
        .filter_map(|(idx, tab)| {
            (idx != state.active_tab && tab.execution.is_some()).then_some(idx)
        })
        .collect();

    let saved = state.active_tab;
    for idx in bg_indices {
        state.swap_active_with_tab(idx);
        let mut bg_errors: u8 = 0;
        let updated = poll_active_slot(client, state, &mut bg_errors, true).await;
        state.swap_active_with_tab(saved);
        if updated {
            state.mark_tab_unread(idx);
            dirty = true;
        }
    }
    dirty
}

async fn poll_active_slot(
    client: &mut Option<ReplClient>,
    state: &mut ReplState,
    observe_errors: &mut u8,
    background: bool,
) -> bool {
    let (Some(conn), Some(exec)) = (client.as_mut(), state.execution.as_ref()) else {
        return false;
    };
    let exec_id = exec.execution_id.clone();
    let after = exec.cursor;
    match conn.observe_execution(&exec_id, after, 128).await {
        Ok(page) => {
            *observe_errors = 0;
            if !page.events.is_empty() || page.termination.is_some() {
                let should_sync = apply_observe_page(state, page);
                if should_sync && let Some(conv_id) = state.conversation.conversation_id.clone() {
                    let replace = state.execution.is_none();
                    let _ = conn.sync_conversation(state, &conv_id, replace).await;
                }
                if state.execution.is_none() {
                    if let Ok(jobs) = conn.list_shell_jobs(16).await {
                        state.shell_jobs = jobs;
                    }
                    if let Some(conv_id) = state.conversation.conversation_id.clone()
                        && let Ok(Some(next_id)) = conn.active_execution(&conv_id).await
                    {
                        state.execution = Some(ActiveExecutionState::new(next_id));
                    }
                }
                return true;
            }
            false
        }
        Err(ReplClientError::Denied(msg)) => {
            state.execution = None;
            if !background {
                state.set_toast(format!("observe denied: {msg}"));
            }
            *observe_errors = 0;
            true
        }
        Err(err) => {
            *observe_errors = observe_errors.saturating_add(1);
            if *observe_errors >= MAX_OBSERVE_ERRORS {
                state.execution = None;
                if !background {
                    state.set_toast(format!("stream lost: {err}"));
                }
                *observe_errors = 0;
            }
            true
        }
    }
}

/// Polls read-only host state while idle across open tabs so detached shell jobs
/// and extension-initiated turns surface automatically without user input.
pub(super) async fn poll_idle_background(
    client: &mut Option<ReplClient>,
    state: &mut ReplState,
    sync_history: bool,
) -> bool {
    let mut changed = false;

    if state.execution.is_none()
        && let (Some(conn), Some(conv_id)) =
            (client.as_mut(), state.conversation.conversation_id.clone())
    {
        if let Ok(Some(exec_id)) = conn.active_execution(&conv_id).await {
            state.execution = Some(ActiveExecutionState::new(exec_id));
            if let Ok(jobs) = conn.list_shell_jobs(16).await {
                state.shell_jobs = jobs;
            }
            let _ = conn.sync_conversation(state, &conv_id, false).await;
            changed = true;
        } else if let Ok(jobs) = conn.list_shell_jobs(16).await
            && jobs != state.shell_jobs
        {
            state.shell_jobs = jobs;
            let _ = conn.sync_conversation(state, &conv_id, true).await;
            changed = true;
        } else if sync_history
            && matches!(
                conn.sync_conversation(state, &conv_id, true).await,
                Ok(true)
            )
        {
            changed = true;
        }
    }

    if sync_history {
        let saved = state.active_tab;
        let idle_bg: Vec<(usize, String)> = state
            .tabs
            .iter()
            .enumerate()
            .filter(|&(idx, tab)| idx != saved && tab.execution.is_none())
            .map(|(idx, tab)| (idx, tab.conversation_id.clone()))
            .collect();
        for (idx, conv_id) in idle_bg {
            let Some(conn) = client.as_mut() else {
                break;
            };
            if let Ok(Some(exec_id)) = conn.active_execution(&conv_id).await {
                state.swap_active_with_tab(idx);
                state.execution = Some(ActiveExecutionState::new(exec_id));
                state.swap_active_with_tab(saved);
                state.mark_tab_unread(idx);
                changed = true;
            }
        }
    }
    changed
}
