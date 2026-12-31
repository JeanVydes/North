//! Typed wrapper for `north.agent-loop.catalog@0.1.0`.

use super::connection::{ReplClient, ReplClientError};
use super::wire::{CatalogWireResponse, EmptyInput, SessionPolicyWire};
use crate::repl::precedence::{
    CatalogAgent, CatalogBinding, CatalogModalityLimit, CatalogSnapshot, EffortSpec, ModelSelector,
    ReasoningCapsView, SessionAgentPolicyView,
};

impl ReplClient {
    /// Fetches the read-only Agent Loop catalog and converts it into a [`CatalogSnapshot`].
    ///
    /// # Errors
    /// Returns [`ReplClientError`] if the server denies or fails the operation.
    pub async fn fetch_catalog(&mut self) -> Result<CatalogSnapshot, ReplClientError> {
        let wire: CatalogWireResponse = self
            .invoke_sync("north.agent-loop.catalog", "0.1.0", EmptyInput {})
            .await?;
        let session_policy = match wire.session_policy {
            SessionPolicyWire::Fixed { agent } => SessionAgentPolicyView::Fixed(agent),
            SessionPolicyWire::WorkspaceAllowList { agents } => {
                SessionAgentPolicyView::WorkspaceAllowList(agents)
            }
            SessionPolicyWire::WorkspaceAllAuthorized => {
                SessionAgentPolicyView::WorkspaceAllAuthorized
            }
            SessionPolicyWire::None => SessionAgentPolicyView::None,
        };
        let agents = wire
            .agents
            .into_iter()
            .map(|a| {
                let default_model = match (a.default_binding, a.default_provider, a.default_model) {
                    (Some(alias), _, _) => Some(ModelSelector::Binding(alias)),
                    (None, Some(provider), Some(model)) => {
                        Some(ModelSelector::ProviderModel { provider, model })
                    }
                    _ => None,
                };
                let default_reasoning = a.default_reasoning.as_deref().and_then(EffortSpec::parse);
                CatalogAgent {
                    id: a.id,
                    name: a.name,
                    default_model,
                    default_reasoning,
                }
            })
            .collect();
        let bindings = wire
            .bindings
            .into_iter()
            .map(|b| {
                let input_modalities: Vec<String> = b
                    .input_modalities
                    .iter()
                    .map(|m| m.modality.clone())
                    .collect();
                let modality_limits = b
                    .input_modalities
                    .into_iter()
                    .map(|m| CatalogModalityLimit {
                        modality: m.modality,
                        mime_types: m.mime_types,
                        max_bytes: m.max_bytes,
                        max_count: m.max_count,
                    })
                    .collect();
                CatalogBinding {
                    alias: b.alias,
                    provider: b.provider,
                    model: b.model,
                    is_default: b.is_default,
                    max_context: b.max_context,
                    input_modalities,
                    modality_limits,
                    reasoning: ReasoningCapsView {
                        supported: b.reasoning.supported,
                        can_disable: b.reasoning.can_disable,
                        efforts: b.reasoning.efforts,
                        default_effort: b.reasoning.default_effort,
                        supports_budget: b.reasoning.supports_budget,
                        max_budget: b.reasoning.max_budget,
                    },
                }
            })
            .collect();
        Ok(CatalogSnapshot {
            session_policy,
            default_agent: wire.default_agent,
            default_binding: wire.default_binding,
            agents,
            bindings,
        })
    }
}
