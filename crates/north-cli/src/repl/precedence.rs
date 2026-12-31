//! Four-level selection precedence for agent, model (separate provider/model), and reasoning.
//!
//! Precedence (highest to lowest):
//! 1. Explicit CLI flag or runtime slash override.
//! 2. Session/conversation override.
//! 3. `repl.toml` default.
//! 4. Server catalog default (agent is NEVER fabricated from list order).

mod resolve;
mod types;

pub use resolve::{resolve_selection, validate_effort};
pub use types::{
    CatalogAgent, CatalogBinding, CatalogModalityLimit, CatalogSnapshot, EffortSpec, ModelSelector,
    ReasoningCapsView, SessionAgentPolicyView,
};

use thiserror::Error;

/// Source layer that won precedence resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionSource {
    /// Explicit CLI flag or runtime slash override.
    Override,
    /// Session or conversation override.
    Session,
    /// `repl.toml` default.
    Config,
    /// Server catalog default.
    ServerDefault,
}

/// Layered inputs for resolving one send request.
#[derive(Clone, Debug, Default)]
pub struct PrecedenceLayers {
    /// CLI/runtime agent override.
    pub agent_override: Option<String>,
    /// Session/conversation agent override.
    pub agent_session: Option<String>,
    /// `repl.toml` default agent.
    pub agent_config: Option<String>,
    /// CLI/runtime model override.
    pub model_override: Option<ModelSelector>,
    /// Session/conversation model override.
    pub model_session: Option<ModelSelector>,
    /// `repl.toml` default model.
    pub model_config: Option<ModelSelector>,
    /// CLI/runtime reasoning override.
    pub effort_override: Option<EffortSpec>,
    /// Session/conversation reasoning override.
    pub effort_session: Option<EffortSpec>,
    /// `repl.toml` default reasoning.
    pub effort_config: Option<EffortSpec>,
}

/// Resolved effective target for one execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectiveSelection {
    /// Resolved agent identifier.
    pub agent: String,
    /// Which layer selected `agent`.
    pub agent_source: SelectionSource,
    /// Resolved binding matched in the catalog.
    pub binding: CatalogBinding,
    /// Explicit model selector to pass on the wire (when overriding agent default).
    pub model_override: Option<ModelSelector>,
    /// Which layer selected the model.
    pub model_source: SelectionSource,
    /// Resolved reasoning override (if explicitly set or non-auto).
    pub reasoning: Option<EffortSpec>,
    /// Which layer selected reasoning.
    pub reasoning_source: Option<SelectionSource>,
}

/// Typed precedence/compatibility error blocking send before hitting the network.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum PrecedenceError {
    /// No explicit agent selected and server has no explicit default (never picks first in list).
    #[error("agent selection required; choose one with /agent <id> (available: {available})")]
    AgentRequired {
        /// Comma-separated list of discovered agent IDs.
        available: String,
    },
    /// Selected agent is not allowed by the active session policy.
    #[error("agent '{agent}' is not allowed by the current session policy")]
    AgentDisallowed {
        /// Rejected agent ID.
        agent: String,
    },
    /// Selected agent does not exist in the catalog.
    #[error("unknown agent '{agent}'")]
    UnknownAgent {
        /// Unknown agent ID.
        agent: String,
    },
    /// Requested model selector does not match any authorized binding.
    #[error("model '{selector}' is not available in the server catalog")]
    ModelUnavailable {
        /// Unmatched selector.
        selector: String,
    },
    /// Requested model selector matched multiple bindings.
    #[error("model '{selector}' is ambiguous; select an exact binding alias")]
    ModelAmbiguous {
        /// Ambiguous selector.
        selector: String,
    },
    /// No model configured anywhere in the 4 layers.
    #[error("no model binding available; configure one with /model <provider/model|alias>")]
    ModelRequired,
    /// Requested reasoning effort is incompatible with the resolved model.
    #[error("reasoning '{requested}' is incompatible with {model}; valid options: {alternatives}")]
    IncompatibleEffort {
        /// Rejected reasoning expression.
        requested: String,
        /// Resolved `provider/model`.
        model: String,
        /// Comma-separated valid alternatives.
        alternatives: String,
    },
}
