//! Typed wrapper for `north.agent-loop.execute@0.3.0` (`submit`, `observe`, `cancel`).

use super::connection::{ReplClient, ReplClientError};
use super::wire::{InputPartWire, MediaSourceWire, ModelOverrideWire, ReasoningOverrideWire};
use super::wire_events::ObservePageWire;
use crate::repl::config::StreamingDeliveryPolicy;
use crate::repl::precedence::{EffectiveSelection, EffortSpec, ModelSelector};
use crate::repl::state::{AttachmentStage, SubmissionPart};
use serde::de::DeserializeOwned;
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

#[derive(Clone, Copy, Serialize)]
struct ActiveInput<'a> {
    action: &'static str,
    conversation: &'a str,
}

#[derive(Deserialize)]
struct ActiveWire {
    #[serde(default)]
    execution: Option<String>,
}

#[derive(Clone, Copy, Serialize)]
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

fn wire_overrides(
    selection: &EffectiveSelection,
) -> (Option<ModelOverrideWire>, Option<ReasoningOverrideWire>) {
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
    (model, reasoning)
}

impl ReplClient {
    async fn invoke_query_fallback<I, O>(&mut self, input: I) -> Result<O, ReplClientError>
    where
        I: Serialize + Copy,
        O: DeserializeOwned,
    {
        if self.use_loop_query {
            match self
                .invoke_sync("north.agent-loop.query", "0.1.0", input)
                .await
            {
                Ok(out) => return Ok(out),
                Err(ReplClientError::NotFound(_)) => {
                    let out = self
                        .invoke_sync("north.agent-loop.execute", "0.3.0", input)
                        .await?;
                    self.use_loop_query = false;
                    return Ok(out);
                }
                Err(err) => return Err(err),
            }
        }
        self.invoke_sync("north.agent-loop.execute", "0.3.0", input)
            .await
    }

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
        let (model, reasoning) = wire_overrides(selection);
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
        self.invoke_sync(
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
        .await
    }

    /// Submits ordered multimodal [`SubmissionPart`]s (supporting interleaved text and
    /// attachment-only prompts) without emitting any chip metadata on the wire.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] if an attachment lacks an uploaded blob ID or the host rejects.
    pub async fn submit_prompt_parts(
        &mut self,
        conversation: &str,
        selection: &EffectiveSelection,
        ordered: &[SubmissionPart],
        delivery: StreamingDeliveryPolicy,
    ) -> Result<SubmitReceipt, ReplClientError> {
        let (model, reasoning) = wire_overrides(selection);
        let mut wire_parts = Vec::with_capacity(ordered.len());
        for part in ordered {
            match part {
                SubmissionPart::Text(text) => {
                    wire_parts.push(InputPartWire::Text { text: text.clone() });
                }
                SubmissionPart::Attachment(item) => {
                    let blob_id = match &item.stage {
                        AttachmentStage::Uploaded { blob_id }
                        | AttachmentStage::Persisted { blob_id } => blob_id.clone(),
                        _ => {
                            return Err(ReplClientError::Client(format!(
                                "attachment '{}' must be uploaded before submit",
                                item.display_name()
                            )));
                        }
                    };
                    wire_parts.push(InputPartWire::Media {
                        kind: item.kind,
                        mime: item.mime.to_owned(),
                        source: MediaSourceWire::Blob { id: blob_id },
                    });
                }
            }
        }
        let (task, parts) = match wire_parts.as_slice() {
            [InputPartWire::Text { text }] => (Some(text.as_str()), None),
            _ => (None, Some(wire_parts)),
        };
        self.invoke_sync(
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
        .await
    }

    /// Queries the currently active execution ID on `conversation`, if any.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    pub async fn active_execution(
        &mut self,
        conversation: &str,
    ) -> Result<Option<String>, ReplClientError> {
        let out: ActiveWire = self
            .invoke_query_fallback(ActiveInput {
                action: "active",
                conversation,
            })
            .await?;
        Ok(out.execution)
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
        self.invoke_query_fallback(ObserveInput {
            action: "observe",
            execution,
            after,
            limit,
        })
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
