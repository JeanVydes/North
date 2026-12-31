//! Concurrent multi-tab execution observation and idle detached-job polling.

use crate::repl::client::{ReplClient, ReplClientError, apply_observe_page};
use crate::repl::state::{ActiveExecutionState, BackgroundJobView, ReplState};
use std::collections::BTreeSet;

const MAX_OBSERVE_ERRORS: u8 = 5;

/// Polls active execution observations across ALL open tabs (focused + background).
///
/// Background tabs that receive new output or finish are marked `unread = true`
/// without disrupting the currently focused tab's transcript or draft.
pub(super) async fn poll_all_executions(
    client: &mut Option<ReplClient>,
    state: &mut ReplState,
) -> bool {
    let mut dirty = false;
    if state.execution.is_some() && poll_active_slot(client, state, false).await {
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
        let updated = poll_active_slot(client, state, true).await;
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
    background: bool,
) -> bool {
    let (Some(conn), Some(exec)) = (client.as_mut(), state.execution.as_ref()) else {
        return false;
    };
    let exec_id = exec.execution_id.clone();
    let after = exec.cursor;
    match conn.observe_execution(&exec_id, after, 128).await {
        Ok(page) => {
            if let Some(slot) = state.execution.as_mut() {
                slot.observe_errors = 0;
            }
            if !page.events.is_empty() || page.termination.is_some() || page.gap {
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
            true
        }
        Err(err) => {
            let expired = if let Some(slot) = state.execution.as_mut() {
                slot.observe_errors = slot.observe_errors.saturating_add(1);
                slot.observe_errors >= MAX_OBSERVE_ERRORS
            } else {
                false
            };
            if expired {
                state.execution = None;
                if !background {
                    state.set_toast(format!("stream lost: {err}"));
                }
                return true;
            }
            false
        }
    }
}

fn changed_job_call_ids(
    prev: &[BackgroundJobView],
    next: &[BackgroundJobView],
) -> BTreeSet<String> {
    let mut changed = BTreeSet::new();
    for job in prev {
        if !next.contains(job)
            && let Some(cid) = &job.call_id
        {
            changed.insert(cid.clone());
        }
    }
    for job in next {
        if !prev.contains(job)
            && let Some(cid) = &job.call_id
        {
            changed.insert(cid.clone());
        }
    }
    changed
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
            let changed_calls = changed_job_call_ids(&state.shell_jobs, &jobs);
            state.shell_jobs = jobs;
            let _ = conn.sync_conversation(state, &conv_id, true).await;
            changed = true;
            if !changed_calls.is_empty() {
                let saved = state.active_tab;
                let bg_targets: Vec<(usize, String)> = state
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|&(idx, tab)| {
                        idx != saved && changed_calls.iter().any(|cid| tab.tools.contains_key(cid))
                    })
                    .map(|(idx, tab)| (idx, tab.conversation_id.clone()))
                    .collect();
                for (idx, bg_conv) in bg_targets {
                    state.swap_active_with_tab(idx);
                    let synced = matches!(
                        conn.sync_conversation(state, &bg_conv, true).await,
                        Ok(true)
                    );
                    state.swap_active_with_tab(saved);
                    if synced {
                        state.mark_tab_unread(idx);
                    }
                }
            }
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
