//! Catalog snapshot and selector types for REPL precedence resolution.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Active session agent-selection policy returned by `north.agent-loop.catalog@0.1.0`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionAgentPolicyView {
    /// Fixed to a single agent identity.
    Fixed(String),
    /// Interactive workspace restricted to an explicit allow-list.
    WorkspaceAllowList(BTreeSet<String>),
    /// Interactive workspace allowing any principal-authorized agent.
    WorkspaceAllAuthorized,
    /// No agent policy attached (e.g. `Service` session).
    None,
}

impl SessionAgentPolicyView {
    /// Returns whether `agent` is allowed under this session policy.
    #[must_use]
    pub fn allows(&self, agent: &str) -> bool {
        match self {
            Self::Fixed(fixed) => fixed == agent,
            Self::WorkspaceAllowList(list) => list.contains(agent),
            Self::WorkspaceAllAuthorized => true,
            Self::None => false,
        }
    }
}

/// Model selector keeping provider and model identities strictly independent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelSelector {
    /// Installation binding alias.
    Binding(String),
    /// Independent native provider and model pair (each may contain slashes).
    ProviderModel {
        /// Native provider identity.
        provider: String,
        /// Native model identity.
        model: String,
    },
}

impl ModelSelector {
    /// Parses `alias`, `provider::model`, or `provider/model` (matching exact alias first).
    #[must_use]
    pub fn parse(raw: &str, catalog: &[CatalogBinding]) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some((provider, model)) = trimmed.split_once("::") {
            let p = provider.trim();
            let m = model.trim();
            if p.is_empty() || m.is_empty() {
                return None;
            }
            return Some(Self::ProviderModel {
                provider: p.to_owned(),
                model: m.to_owned(),
            });
        }
        if catalog.iter().any(|b| b.alias == trimmed) {
            return Some(Self::Binding(trimmed.to_owned()));
        }
        for binding in catalog {
            if format!("{}/{}", binding.provider, binding.model) == trimmed {
                return Some(Self::ProviderModel {
                    provider: binding.provider.clone(),
                    model: binding.model.clone(),
                });
            }
        }
        if let Some((provider, model)) = trimmed.split_once('/') {
            let p = provider.trim();
            let m = model.trim();
            if !p.is_empty() && !m.is_empty() {
                return Some(Self::ProviderModel {
                    provider: p.to_owned(),
                    model: m.to_owned(),
                });
            }
        }
        Some(Self::Binding(trimmed.to_owned()))
    }

    /// Compact display string.
    #[must_use]
    pub fn display(&self) -> String {
        match self {
            Self::Binding(alias) => alias.clone(),
            Self::ProviderModel { provider, model } => format!("{provider}/{model}"),
        }
    }
}

/// Reasoning override expression validated against the effective model's capabilities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EffortSpec {
    /// Automatic provider/model default.
    Auto,
    /// Explicitly disabled (`can_disable == true` required).
    Off,
    /// Named effort level (`minimal`, `low`, `medium`, `high`, `xhigh`, `max`).
    Effort(String),
    /// Explicit reasoning token budget (`supports_budget == true` required).
    Budget(u32),
}

impl EffortSpec {
    /// Parses a user-supplied reasoning effort expression.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().to_ascii_lowercase();
        let lower = trimmed.strip_prefix("effort:").unwrap_or(&trimmed);
        match lower {
            "auto" => Some(Self::Auto),
            "off" | "none" | "disabled" => Some(Self::Off),
            "minimal" | "low" | "medium" | "high" | "xhigh" | "max" => {
                Some(Self::Effort(lower.to_owned()))
            }
            other => {
                let num = other.strip_prefix("budget:")?;
                let tokens = num.parse::<u32>().ok()?;
                (tokens > 0).then_some(Self::Budget(tokens))
            }
        }
    }

    /// Canonical display string.
    #[must_use]
    pub fn display(&self) -> String {
        match self {
            Self::Auto => "auto".to_owned(),
            Self::Off => "off".to_owned(),
            Self::Effort(level) => level.clone(),
            Self::Budget(tokens) => format!("budget:{tokens}"),
        }
    }
}

/// Catalog summary of one model binding's reasoning capabilities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReasoningCapsView {
    /// Whether reasoning is supported at all.
    pub supported: bool,
    /// Whether reasoning can be disabled.
    pub can_disable: bool,
    /// Supported named efforts.
    pub efforts: Vec<String>,
    /// Optional default effort name.
    pub default_effort: Option<String>,
    /// Whether an explicit token budget is supported.
    pub supports_budget: bool,
    /// Optional maximum token budget.
    pub max_budget: Option<u32>,
}

impl ReasoningCapsView {
    /// Human-readable list of valid effort options for this model.
    #[must_use]
    pub fn valid_alternatives(&self) -> Vec<String> {
        let mut out = vec!["auto".to_owned()];
        if self.can_disable {
            out.push("off".to_owned());
        }
        if self.supported {
            for effort in &self.efforts {
                out.push(effort.clone());
            }
            if self.supports_budget {
                let suffix = self
                    .max_budget
                    .map_or_else(|| "<n>".to_owned(), |max| format!("1..={max}"));
                out.push(format!("budget:{suffix}"));
            }
        }
        out
    }
}

/// Per-modality capability limits reported by `north.agent-loop.catalog@0.1.0`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogModalityLimit {
    /// Modality identifier (`text`, `image`, `document`, `audio`, `video`).
    pub modality: String,
    /// Accepted MIME types when explicitly declared (empty means modality-level acceptance).
    pub mime_types: Vec<String>,
    /// Maximum single attachment size in bytes when declared.
    pub max_bytes: Option<u64>,
    /// Maximum attachments of this modality per request when declared.
    pub max_count: Option<u32>,
}

/// Catalog descriptor of one authorized model binding (zero credentials).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogBinding {
    /// Local binding alias.
    pub alias: String,
    /// Native provider identity.
    pub provider: String,
    /// Native model identity.
    pub model: String,
    /// Whether this is the explicitly configured server default.
    pub is_default: bool,
    /// Maximum context tokens, when declared.
    pub max_context: Option<u64>,
    /// Supported input modalities (`text`, `image`, `document`, etc.).
    pub input_modalities: Vec<String>,
    /// Detailed per-modality MIME, size, and count limits.
    pub modality_limits: Vec<CatalogModalityLimit>,
    /// Effective reasoning capabilities.
    pub reasoning: ReasoningCapsView,
}

/// Catalog descriptor of one agent definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogAgent {
    /// Agent identifier.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Agent's optional default model selector.
    pub default_model: Option<ModelSelector>,
    /// Agent's optional default reasoning effort.
    pub default_reasoning: Option<EffortSpec>,
}

/// Effective catalog snapshot consumed by precedence and command completion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogSnapshot {
    /// Active session policy.
    pub session_policy: SessionAgentPolicyView,
    /// Explicitly configured default agent (never first in list).
    pub default_agent: Option<String>,
    /// Explicitly configured default binding alias.
    pub default_binding: Option<String>,
    /// Discovered agents.
    pub agents: Vec<CatalogAgent>,
    /// Authorized model bindings.
    pub bindings: Vec<CatalogBinding>,
}
