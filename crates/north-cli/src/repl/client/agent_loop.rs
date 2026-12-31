//! Typed wrapper for `north.agent-loop.execute@0.3.0` (`submit`, `observe`, `cancel`).

use super::connection::{ReplClient, ReplClientError};
use super::wire::{InputPartWire, MediaSourceWire, ModelOverrideWire, ReasoningOverrideWire};
use super::wire_events::ObservePageWire;
use crate::repl::config::StreamingDeliveryPolicy;
use crate::repl::precedence::{EffectiveSelection, EffortSpec, ModelSelector};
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
    delivery: &'static str,
    wake: &'static str,
}

/// Receipt returned by `north.agent-loop.execute@0.3.0` (`submit`).
#[derive(Clone, Debug, Deserialize)]
pub struct SubmitReceipt {
    /// Admission disposition (`started`, `steered`, `queued`, `interrupting`, `duplicate-*`).
    #[serde(default)]
    pub disposition: String,
    /// Execution ID when started, steered, or interrupting.
    #[serde(default)]
    pub execution: Option<String>,
}

#[derive(Serialize)]
struct ActiveInput<'a> {
    action: &'static str,
    conversation: &'a str,
}

#[derive(Deserialize)]
struct ActiveWire {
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
        delivery: StreamingDeliveryPolicy,
    ) -> Result<SubmitReceipt, ReplClientError> {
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
        let receipt: SubmitReceipt = self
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
                    delivery: delivery.wire_value(),
                    wake: "wake-if-idle",
                },
            )
            .await?;
        Ok(receipt)
    }

    /// Queries the currently active execution ID on `conversation`, if any.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    pub async fn active_execution(
        &mut self,
        conversation: &str,
    ) -> Result<Option<String>, ReplClientError> {
        if self.use_loop_query {
            match self
                .invoke_sync::<_, ActiveWire>(
                    "north.agent-loop.query",
                    "0.1.0",
                    ActiveInput {
                        action: "active",
                        conversation,
                    },
                )
                .await
            {
                Ok(out) => return Ok(out.execution),
                Err(ReplClientError::NotFound(_)) => {
                    let out: ActiveWire = self
                        .invoke_sync(
                            "north.agent-loop.execute",
                            "0.3.0",
                            ActiveInput {
                                action: "active",
                                conversation,
                            },
                        )
                        .await?;
                    self.use_loop_query = false;
                    return Ok(out.execution);
                }
                Err(err) => return Err(err),
            }
        }
        let out: ActiveWire = self
            .invoke_sync(
                "north.agent-loop.execute",
                "0.3.0",
                ActiveInput {
                    action: "active",
                    conversation,
                },
            )
            .await?;
        Ok(out.execution)
    }

    /// Reads one cursor-addressed page of execution observations, preferring the
    /// `ReadOnly` `north.agent-loop.query@0.1.0` contract (so polling never
    /// consumes mutable execution slots) and falling back cleanly to
    /// `north.agent-loop.execute@0.3.0` on older hosts.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    pub async fn observe_execution(
        &mut self,
        execution: &str,
        after: Option<u64>,
        limit: usize,
    ) -> Result<ObservePageWire, ReplClientError> {
        if self.use_loop_query {
            match self
                .invoke_sync(
                    "north.agent-loop.query",
                    "0.1.0",
                    ObserveInput {
                        action: "observe",
                        execution,
                        after,
                        limit,
                    },
                )
                .await
            {
                Ok(page) => return Ok(page),
                Err(ReplClientError::NotFound(_)) => {
                    let page = self
                        .invoke_sync(
                            "north.agent-loop.execute",
                            "0.3.0",
                            ObserveInput {
                                action: "observe",
                                execution,
                                after,
                                limit,
                            },
                        )
                        .await?;
                    self.use_loop_query = false;
                    return Ok(page);
                }
                Err(err) => return Err(err),
            }
        }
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
