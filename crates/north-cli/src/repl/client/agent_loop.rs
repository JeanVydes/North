//! Typed wrapper for `north.agent-loop.execute@0.3.0` (`submit`, `observe`, `cancel`).

use super::connection::{ReplClient, ReplClientError};
use super::wire::{InputPartWire, MediaSourceWire, ModelOverrideWire, ReasoningOverrideWire};
use super::wire_events::{LoopEventWire, ObservePageWire};
use crate::repl::precedence::{EffectiveSelection, EffortSpec, ModelSelector};
use crate::repl::state::{
    ActiveExecutionState, BudgetConfidenceView, CompactionNotice, MessageVisibility, ReplState,
    ToolCardState, ToolCardStatus, TranscriptEntry, TranscriptRole,
};
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
struct SubmitInput<'a> {
    action: &'static str,
    conversation: &'a str,
    agent: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<ModelOverrideWire>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<ReasoningOverrideWire>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parts: Option<Vec<InputPartWire>>,
}

#[derive(Deserialize)]
struct SubmitReceiptWire {
    #[serde(default)]
    execution: Option<String>,
}

#[derive(Serialize)]
struct ObserveInput<'a> {
    action: &'static str,
    execution: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    after: Option<u64>,
    limit: usize,
}

#[derive(Serialize)]
struct CancelInput<'a> {
    action: &'static str,
    execution: &'a str,
}

#[derive(Deserialize)]
struct CancelWire {
    #[serde(default)]
    status: String,
}

impl ReplClient {
    /// Submits a prompt (and optional uploaded blob IDs) to `north.agent-loop.execute@0.3.0`.
    /// Never retries automatically on indeterminate failure.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    pub async fn submit_prompt(
        &mut self,
        conversation: &str,
        selection: &EffectiveSelection,
        text: &str,
        uploaded: &[(&'static str, &'static str, String)],
    ) -> Result<Option<String>, ReplClientError> {
        let model = selection.model_override.as_ref().map(|m| match m {
            ModelSelector::Binding(binding) => ModelOverrideWire::Binding {
                binding: binding.clone(),
            },
            ModelSelector::ProviderModel { provider, model } => ModelOverrideWire::Model {
                provider: provider.clone(),
                model: model.clone(),
            },
        });
        let reasoning = selection.reasoning.as_ref().map(|r| match r {
            EffortSpec::Auto => ReasoningOverrideWire::Auto,
            EffortSpec::Off => ReasoningOverrideWire::Off,
            EffortSpec::Effort(effort) => ReasoningOverrideWire::Effort {
                effort: effort.clone(),
            },
            EffortSpec::Budget(tokens) => ReasoningOverrideWire::Budget { tokens: *tokens },
        });
        let (task, parts) = if uploaded.is_empty() {
            (Some(text), None)
        } else {
            let mut list = vec![InputPartWire::Text {
                text: text.to_owned(),
            }];
            for (kind, mime, blob_id) in uploaded {
                list.push(InputPartWire::Media {
                    kind,
                    mime: (*mime).to_owned(),
                    source: MediaSourceWire::Blob {
                        id: blob_id.clone(),
                    },
                });
            }
            (None, Some(list))
        };
        let receipt: SubmitReceiptWire = self
            .invoke_sync(
                "north.agent-loop.execute",
                "0.3.0",
                SubmitInput {
                    action: "submit",
                    conversation,
                    agent: &selection.agent,
                    model,
                    reasoning,
                    task,
                    parts,
                },
            )
            .await?;
        Ok(receipt.execution)
    }

    /// Reads one cursor-addressed page of execution observations.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    pub async fn observe_execution(
        &mut self,
        execution: &str,
        after: Option<u64>,
        limit: usize,
    ) -> Result<ObservePageWire, ReplClientError> {
        self.invoke_sync(
            "north.agent-loop.execute",
            "0.3.0",
            ObserveInput {
                action: "observe",
                execution,
                after,
                limit,
            },
        )
        .await
    }

    /// Requests cancellation of an active loop execution.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    pub async fn cancel_execution(&mut self, execution: &str) -> Result<String, ReplClientError> {
        let out: CancelWire = self
            .invoke_sync(
                "north.agent-loop.execute",
                "0.3.0",
                CancelInput {
                    action: "cancel",
                    execution,
                },
            )
            .await?;
        Ok(out.status)
    }
}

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
            state.toast = Some(format!("execution ended: {reason}"));
        }
    }
}
