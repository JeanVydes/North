//! Applies decoded observation pages onto [`ReplState`] and finalizes settled turns.

use super::wire_events::{LoopEventWire, ObservePageWire};
use crate::repl::state::{
    ActiveExecutionState, BudgetConfidenceView, CompactionNotice, ExecutionPhaseView, LiveStep,
    MessageVisibility, ReasoningBlock, ReplState, ToolCardStatus, TranscriptEntry, TranscriptRole,
};

/// Applies one decoded observation page onto [`ReplState`] and finalizes settled turns.
///
/// Returns `true` when canonical conversation history should be synchronized
/// (after a tool settles, a message commits, or the execution terminates).
#[allow(
    clippy::too_many_lines,
    reason = "exhaustive observation event dispatch and chronological finalization"
)]
pub fn apply_observe_page(state: &mut ReplState, page: ObservePageWire) -> bool {
    let mut terminal_reason = page.termination;
    let mut saw_terminal_event = false;
    let page_was_empty = page.events.is_empty();
    let mut should_sync = page.gap;
    {
        if state.execution.is_none() {
            state.execution = Some(ActiveExecutionState::new(page.execution.clone()));
        }
        for entry in page.events {
            if state
                .execution
                .as_ref()
                .and_then(|e| e.cursor)
                .is_some_and(|c| entry.cursor <= c)
            {
                continue;
            }
            if let Some(exec) = state.execution.as_mut() {
                exec.cursor = Some(entry.cursor);
            }
            match entry.event {
                LoopEventWire::PhaseChanged { phase } => {
                    if let Some(exec) = state.execution.as_mut() {
                        exec.phase = ExecutionPhaseView::from_wire(&phase);
                    }
                }
                LoopEventWire::ProvisionalTextDelta { text } => {
                    if let Some(exec) = state.execution.as_mut() {
                        exec.push_text_delta(&text);
                    }
                }
                LoopEventWire::ProvisionalReasoningDelta { index, text } => {
                    let default_expanded = state.reasoning_expanded_default;
                    if let Some(exec) = state.execution.as_mut() {
                        exec.push_reasoning_delta_with_default(index, &text, default_expanded);
                    }
                }
                LoopEventWire::ProvisionalToolCallStarted { call_id, name }
                | LoopEventWire::ToolStarted { call_id, name } => {
                    let _ = state.ensure_tool_card(call_id.clone(), name);
                    if let Some(exec) = state.execution.as_mut() {
                        exec.record_tool_call(&call_id);
                    }
                }
                LoopEventWire::ToolProgress {
                    call_id,
                    stream,
                    message,
                } => {
                    let is_stderr = stream
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case("stderr"));
                    state
                        .ensure_tool_card(call_id, "tool".to_owned())
                        .push_output(is_stderr, message);
                }
                LoopEventWire::ToolSettled {
                    call_id,
                    status,
                    duration_ms,
                } => {
                    should_sync = true;
                    let card = state.ensure_tool_card(call_id, "tool".to_owned());
                    card.duration_ms = duration_ms;
                    card.status = match status.as_str() {
                        "completed" => ToolCardStatus::Completed,
                        "cancelled" => ToolCardStatus::Cancelled,
                        "disclosure-denied" | "disclosure_denied" => {
                            ToolCardStatus::DisclosureDenied
                        }
                        "not-executed" | "not_executed" => ToolCardStatus::NotExecuted,
                        _ => ToolCardStatus::Failed,
                    };
                }
                LoopEventWire::ContextBudgetUpdated {
                    used_tokens,
                    limit_tokens,
                    remaining_tokens,
                    percent_used,
                    confidence,
                    source,
                } => {
                    let conf = match confidence.to_ascii_lowercase().as_str() {
                        "exact" => BudgetConfidenceView::Exact,
                        "estimated" => BudgetConfidenceView::Estimated,
                        _ => BudgetConfidenceView::Unavailable,
                    };
                    let pct = percent_used.map(|p| u8::try_from(p.min(100)).unwrap_or(100));
                    state.budget.apply(
                        used_tokens.unwrap_or(0),
                        limit_tokens,
                        remaining_tokens,
                        pct,
                        conf,
                        source,
                    );
                }
                LoopEventWire::ContextCompacted { strategy } => {
                    let detail = if strategy.is_empty() {
                        "context compacted".to_owned()
                    } else {
                        format!("compacted ({strategy})")
                    };
                    state.conversation.last_compaction =
                        Some(CompactionNotice::ContextCompacted { detail });
                    state.conversation.compactions_applied =
                        state.conversation.compactions_applied.saturating_add(1);
                }
                LoopEventWire::RetryScheduled {
                    retry_attempt,
                    reason,
                    ..
                } => {
                    if let Some(exec) = state.execution.as_mut() {
                        exec.phase = ExecutionPhaseView::Retrying;
                        exec.last_retry_reason = Some(reason.clone());
                    }
                    state.set_toast(format!("retrying (#{retry_attempt}): {reason}"));
                }
                LoopEventWire::RetryStarted { .. } => {
                    if let Some(exec) = state.execution.as_mut() {
                        exec.phase = ExecutionPhaseView::Preparing;
                    }
                }
                LoopEventWire::MessageCommitted {} => {
                    should_sync = true;
                }
                LoopEventWire::Terminal { outcome } => {
                    terminal_reason = Some(outcome.termination);
                    saw_terminal_event = true;
                    should_sync = true;
                }
                LoopEventWire::Other => {}
            }
        }
        if let Some(next) = page.next_cursor
            && let Some(exec) = state.execution.as_mut()
        {
            exec.cursor = Some(next);
        }
    }
    let finalize = saw_terminal_event || (terminal_reason.is_some() && page_was_empty);
    if finalize
        && let Some(reason) = terminal_reason
        && let Some(finished) = state.execution.take()
    {
        should_sync = true;
        let retry_detail = finished.last_retry_reason.clone();
        flush_finished_execution(state, finished);
        if reason != "completed" {
            let msg = match retry_detail {
                Some(detail) if !detail.is_empty() => {
                    format!("execution ended: {reason} ({detail})")
                }
                _ => format!("execution ended: {reason}"),
            };
            state.set_toast(msg.clone());
            state.push_local_notice(TranscriptEntry {
                id: format!("term-{}", state.transcript.len()),
                role: TranscriptRole::System,
                visibility: MessageVisibility::UserVisible,
                text: msg,
                reasoning: Vec::new(),
                tool_call_ids: Vec::new(),
            });
        }
    }
    should_sync
}

fn flush_finished_execution(state: &mut ReplState, finished: ActiveExecutionState) {
    if finished.steps.is_empty() {
        if !finished.text.is_empty() || !finished.reasoning.is_empty() {
            state.push_entry(TranscriptEntry {
                id: finished.execution_id,
                role: TranscriptRole::Assistant,
                visibility: MessageVisibility::UserVisible,
                text: finished.text,
                reasoning: finished.reasoning,
                tool_call_ids: Vec::new(),
            });
        }
        return;
    }
    let mut pending_text = String::new();
    let mut pending_reasoning: Vec<ReasoningBlock> = Vec::new();
    let mut segment: usize = 0;
    let flush_assistant = |state: &mut ReplState,
                           seg: &mut usize,
                           exec_id: &str,
                           text: &mut String,
                           reasoning: &mut Vec<ReasoningBlock>| {
        if !text.is_empty() || !reasoning.is_empty() {
            let id = format!("{exec_id}-{seg}");
            *seg = seg.saturating_add(1);
            state.push_entry(TranscriptEntry {
                id,
                role: TranscriptRole::Assistant,
                visibility: MessageVisibility::UserVisible,
                text: std::mem::take(text),
                reasoning: std::mem::take(reasoning),
                tool_call_ids: Vec::new(),
            });
        }
    };
    for step in finished.steps {
        match step {
            LiveStep::Reasoning(idx) => {
                if let Some(block) = finished.reasoning.iter().find(|b| b.index == idx) {
                    pending_reasoning.push(block.clone());
                }
            }
            LiveStep::Text(chunk) => pending_text.push_str(&chunk),
            LiveStep::Tool(call_id) => {
                flush_assistant(
                    state,
                    &mut segment,
                    &finished.execution_id,
                    &mut pending_text,
                    &mut pending_reasoning,
                );
                state.push_entry(TranscriptEntry {
                    id: call_id.clone(),
                    role: TranscriptRole::Tool,
                    visibility: MessageVisibility::UserVisible,
                    text: String::new(),
                    reasoning: Vec::new(),
                    tool_call_ids: vec![call_id],
                });
            }
        }
    }
    flush_assistant(
        state,
        &mut segment,
        &finished.execution_id,
        &mut pending_text,
        &mut pending_reasoning,
    );
}
