//! Applies decoded observation pages onto [`ReplState`] and finalizes settled turns.

use super::wire_events::{LoopEventWire, ObservePageWire};
use crate::repl::state::{
    ActiveExecutionState, BudgetConfidenceView, CompactionNotice, ExecutionPhaseView,
    MessageVisibility, ReplState, ToolCardState, ToolCardStatus, TranscriptEntry, TranscriptRole,
};

/// Applies one decoded observation page onto [`ReplState`] and finalizes settled turns.
#[allow(
    clippy::too_many_lines,
    reason = "exhaustive observation event dispatch"
)]
pub fn apply_observe_page(state: &mut ReplState, page: ObservePageWire) {
    let mut terminal_reason = page.termination;
    {
        let exec = state
            .execution
            .get_or_insert_with(|| ActiveExecutionState::new(page.execution.clone()));
        for entry in page.events {
            exec.cursor = Some(entry.cursor);
            match entry.event {
                LoopEventWire::PhaseChanged { phase } => {
                    exec.phase = ExecutionPhaseView::from_wire(&phase);
                }
                LoopEventWire::ProvisionalTextDelta { text } => exec.push_text_delta(&text),
                LoopEventWire::ProvisionalReasoningDelta { index, text } => {
                    exec.push_reasoning_delta(index, &text);
                }
                LoopEventWire::ProvisionalToolCallStarted { call_id, name }
                | LoopEventWire::ToolStarted { call_id, name } => {
                    let card = state
                        .tools
                        .entry(call_id.clone())
                        .or_insert_with(|| ToolCardState::new(call_id, name.clone()));
                    if card.name == "tool" {
                        card.name = name;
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
                        .tools
                        .entry(call_id.clone())
                        .or_insert_with(|| ToolCardState::new(call_id, "tool".to_owned()))
                        .push_output(is_stderr, message);
                }
                LoopEventWire::ToolSettled {
                    call_id,
                    status,
                    duration_ms,
                } => {
                    let card = state
                        .tools
                        .entry(call_id.clone())
                        .or_insert_with(|| ToolCardState::new(call_id, "tool".to_owned()));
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
                }
                LoopEventWire::Terminal { outcome } => {
                    terminal_reason = Some(outcome.termination);
                }
                LoopEventWire::Other => {}
            }
        }
        if let Some(next) = page.next_cursor {
            exec.cursor = Some(next);
        }
    }
    if let Some(reason) = terminal_reason
        && let Some(finished) = state.execution.take()
    {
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
        if reason != "completed" {
            state.set_toast(format!("execution ended: {reason}"));
        }
    }
}
