//! Active execution observation and idle detached-job/conversation polling.

use crate::repl::client::{ReplClient, ReplClientError, apply_observe_page};
use crate::repl::state::{ActiveExecutionState, ReplState};

const MAX_OBSERVE_ERRORS: u8 = 5;

/// Polls one observation page for the active execution, syncing canonical
/// conversation history and background shell jobs at tool/turn boundaries.
pub(super) async fn poll_execution(
    client: &mut Option<ReplClient>,
    state: &mut ReplState,
    observe_errors: &mut u8,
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
            state.set_toast(format!("observe denied: {msg}"));
            *observe_errors = 0;
            true
        }
        Err(err) => {
            *observe_errors = observe_errors.saturating_add(1);
            if *observe_errors >= MAX_OBSERVE_ERRORS {
                state.execution = None;
                state.set_toast(format!("stream lost: {err}"));
                *observe_errors = 0;
            }
            true
        }
    }
}

/// Polls read-only host state while idle so detached shell jobs and
/// extension-initiated turns surface automatically without user input.
pub(super) async fn poll_idle_background(
    client: &mut Option<ReplClient>,
    state: &mut ReplState,
    sync_history: bool,
) -> bool {
    if state.execution.is_some() {
        return false;
    }
    let (Some(conn), Some(conv_id)) = (client.as_mut(), state.conversation.conversation_id.clone())
    else {
        return false;
    };

    if let Ok(Some(exec_id)) = conn.active_execution(&conv_id).await {
        state.execution = Some(ActiveExecutionState::new(exec_id));
        if let Ok(jobs) = conn.list_shell_jobs(16).await {
            state.shell_jobs = jobs;
        }
        let _ = conn.sync_conversation(state, &conv_id, false).await;
        return true;
    }

    let mut changed = false;
    if let Ok(jobs) = conn.list_shell_jobs(16).await
        && jobs != state.shell_jobs
    {
        state.shell_jobs = jobs;
        changed = true;
        let _ = conn.sync_conversation(state, &conv_id, true).await;
    } else if sync_history
        && matches!(
            conn.sync_conversation(state, &conv_id, true).await,
            Ok(true)
        )
    {
        changed = true;
    }
    changed
}
