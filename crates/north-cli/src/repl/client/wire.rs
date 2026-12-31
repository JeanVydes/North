//! Typed request/catalog wire DTOs matching `north.agent-loop.{catalog@0.1.0,execute@0.3.0}`
//! and `north.conversations@0.2.0`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Empty request payload reused by zero-field operations.
#[derive(Clone, Debug, Default, Serialize)]
pub(super) struct EmptyInput {}

/// Wire request for `north.conversations.create@0.2.0`.
#[derive(Clone, Debug, Serialize)]
pub(super) struct CreateConversationInput<'a> {
    pub(super) name: &'a str,
}

/// Wire response for `north.conversations.create@0.2.0`.
#[derive(Clone, Debug, Deserialize)]
pub(super) struct CreatedConversationWire {
    pub(super) conversation: String,
}

/// Wire request for `north.conversations.list@0.2.0`.
#[derive(Clone, Debug, Serialize)]
pub(super) struct ListConversationsInput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) after: Option<String>,
    pub(super) limit: usize,
}

/// Wire response for `north.conversations.list@0.2.0`.
#[derive(Clone, Debug, Deserialize)]
pub(super) struct ListedConversationsWire {
    #[serde(default)]
    pub(super) conversations: Vec<ConversationSummaryWire>,
    #[serde(default)]
    pub(super) next: Option<String>,
}

/// One listed conversation summary.
#[derive(Clone, Debug, Deserialize)]
pub(super) struct ConversationSummaryWire {
    pub(super) conversation: String,
    #[serde(default)]
    pub(super) name: Option<String>,
    #[serde(default)]
    pub(super) unavailable: bool,
}

/// Exact snapshot pinned by `north.conversations.read@0.2.0`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ConversationSnapshotWire {
    pub(super) segment: String,
    pub(super) through: u64,
    pub(super) commit: String,
    pub(super) revision: u64,
    pub(super) content_revision: u64,
    #[serde(default)]
    pub(super) record_count: u64,
    #[serde(default)]
    pub(super) transition_seed_messages: u64,
}

/// Wire request for `north.conversations.read@0.2.0`.
#[derive(Clone, Debug, Serialize)]
pub(super) struct ReadConversationInput<'a> {
    pub(super) conversation: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) snapshot: Option<ConversationSnapshotWire>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) after: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) limit: Option<usize>,
}

/// Wire response for `north.conversations.read@0.2.0`.
#[derive(Clone, Debug, Deserialize)]
pub(super) struct ReadConversationWire {
    #[serde(default)]
    pub(super) snapshot: Option<ConversationSnapshotWire>,
    #[serde(default)]
    pub(super) entries: Vec<ConversationEntryWire>,
    #[serde(default)]
    pub(super) next: Option<u64>,
}

/// One persisted conversation entry with provenance.
#[derive(Clone, Debug, Deserialize)]
pub(super) struct ConversationEntryWire {
    #[serde(default)]
    pub(super) sequence: u64,
    pub(super) provenance: ProvenanceWire,
    pub(super) message: norte_core::Message,
}

/// Wire provenance matching `north_conversations::contract::MessageProvenanceWire`.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum ProvenanceWire {
    User,
    Model,
    Extension {
        #[expect(dead_code, reason = "wire field kept for strict schema match")]
        extension: String,
        #[serde(default)]
        visibility: VisibilityWire,
    },
    #[serde(other)]
    Other,
}

/// Wire visibility matching `north_conversations::ExtensionVisibility`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum VisibilityWire {
    UserVisible,
    ActivityOnly,
    #[default]
    Internal,
}

/// Wire response for `north.agent-loop.catalog@0.1.0`.
#[derive(Clone, Debug, Deserialize)]
pub struct CatalogWireResponse {
    /// Session agent policy.
    pub session_policy: SessionPolicyWire,
    /// Explicit default agent ID, if configured.
    pub default_agent: Option<String>,
    /// Explicit default binding alias, if configured.
    pub default_binding: Option<String>,
    /// Configured agents.
    pub agents: Vec<AgentInfoWire>,
    /// Authorized credential-free model bindings.
    pub bindings: Vec<BindingInfoWire>,
}

/// Active session policy wire enum.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum SessionPolicyWire {
    /// Fixed single agent.
    Fixed {
        /// Agent ID.
        agent: String,
    },
    /// Workspace allow list.
    WorkspaceAllowList {
        /// Allowed agent IDs.
        agents: BTreeSet<String>,
    },
    /// Workspace allowing all authorized agents.
    WorkspaceAllAuthorized,
    /// No policy (service session).
    None,
}

/// Agent summary from catalog.
#[derive(Clone, Debug, Deserialize)]
pub struct AgentInfoWire {
    /// Agent ID.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Optional default binding alias.
    pub default_binding: Option<String>,
    /// Optional default provider.
    pub default_provider: Option<String>,
    /// Optional default model.
    pub default_model: Option<String>,
    /// Optional default reasoning expression.
    pub default_reasoning: Option<String>,
}

/// Modality descriptor from catalog.
#[derive(Clone, Debug, Deserialize)]
pub struct ModalityLimitWire {
    /// Modality name (`text`, `image`, `document`, etc.).
    pub modality: String,
    /// Optional explicit MIME allow-list declared by the model/provider.
    #[serde(default)]
    pub mime_types: Vec<String>,
    /// Optional maximum single-item byte size declared by the model/provider.
    #[serde(default)]
    pub max_bytes: Option<u64>,
    /// Optional maximum items of this modality per prompt.
    #[serde(default)]
    pub max_count: Option<u32>,
}

/// Reasoning capability descriptor from catalog.
#[derive(Clone, Debug, Deserialize)]
pub struct ReasoningCapsWire {
    /// Whether reasoning is supported.
    pub supported: bool,
    /// Whether reasoning can be disabled.
    pub can_disable: bool,
    /// Supported named efforts.
    pub efforts: Vec<String>,
    /// Default effort, when declared.
    pub default_effort: Option<String>,
    /// Whether budget mode is supported.
    pub supports_budget: bool,
    /// Max budget tokens, when declared.
    pub max_budget: Option<u32>,
}

/// Model binding descriptor from catalog.
#[derive(Clone, Debug, Deserialize)]
pub struct BindingInfoWire {
    /// Local binding alias.
    pub alias: String,
    /// Native provider identity.
    pub provider: String,
    /// Native model identity.
    pub model: String,
    /// Default flag.
    pub is_default: bool,
    /// Context limit tokens.
    pub max_context: Option<u64>,
    /// Supported input modalities.
    pub input_modalities: Vec<ModalityLimitWire>,
    /// Reasoning capabilities.
    pub reasoning: ReasoningCapsWire,
}

/// Wire model override for `north.agent-loop.execute@0.3.0`.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "mode", rename_all = "kebab-case")]
pub(super) enum ModelOverrideWire {
    Binding { binding: String },
    Model { provider: String, model: String },
}

/// Wire reasoning override for `north.agent-loop.execute@0.3.0`.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "mode", rename_all = "kebab-case")]
pub(super) enum ReasoningOverrideWire {
    Auto,
    Off,
    Effort { effort: String },
    Budget { tokens: u32 },
}

/// Wire input part for multimodal prompts.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub(super) enum InputPartWire {
    Text {
        text: String,
    },
    Media {
        kind: &'static str,
        mime: String,
        source: MediaSourceWire,
    },
}

/// Wire media source referencing an uploaded content-addressed blob.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "source", rename_all = "kebab-case")]
pub(super) enum MediaSourceWire {
    Blob { id: String },
}
