//! Lookup, snapshot-consistent read and historical resolution wire DTOs.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{ConversationSnapshotWire, EntryWire};

/// Wire request for `north.conversations.get`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetConversationInput {
    /// Conversation identifier.
    pub conversation: String,
}

/// Wire response for `north.conversations.get`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetConversationOutput {
    /// Conversation identifier.
    pub conversation: String,
    /// Effective conversation name.
    pub name: String,
    /// Whole-conversation revision.
    pub revision: u64,
    /// Operative-history revision.
    pub content_revision: u64,
    /// Last committed modification time (RFC 3339 UTC).
    pub updated_at: String,
}

/// Wire request for `north.conversations.read`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadConversationInput {
    /// Conversation identifier.
    pub conversation: String,
    /// Snapshot returned by the first page; omit to start at the active head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<ConversationSnapshotWire>,
    /// Resume after this committed sequence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<u64>,
    /// Maximum entries to return, 1..=256 (default 64).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// Wire response for `north.conversations.read`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadConversationOutput {
    /// Conversation identifier.
    pub conversation: String,
    /// Exact snapshot pinned for this page; pass it back unchanged to
    /// read later pages of the same history.
    pub snapshot: ConversationSnapshotWire,
    /// Committed entries in snapshot order, each with its complete native
    /// Norte message.
    pub entries: Vec<EntryWire>,
    /// Resume sequence for the next page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<u64>,
}

/// Wire request for `north.conversations.resolve`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolveConversationInput {
    /// Conversation identifier.
    pub conversation: String,
    /// Segment containing the message.
    pub segment: String,
    /// Stable item identity.
    pub item: String,
}

/// Wire response for `north.conversations.resolve`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolveConversationOutput {
    /// Resolved entry, or `None` when the reference is absent.
    pub entry: Option<EntryWire>,
}

/// Draft 2020-12 JSON Schema of the get input.
#[must_use]
pub fn get_input_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<GetConversationInput>()
}

/// Draft 2020-12 JSON Schema of the serialized get output.
#[must_use]
pub fn get_output_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<GetConversationOutput>()
}

/// Draft 2020-12 JSON Schema of the read input.
#[must_use]
pub fn read_input_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<ReadConversationInput>()
}

/// Draft 2020-12 JSON Schema of the serialized read output.
#[must_use]
pub fn read_output_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<ReadConversationOutput>()
}

/// Draft 2020-12 JSON Schema of the resolve input.
#[must_use]
pub fn resolve_input_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<ResolveConversationInput>()
}

/// Draft 2020-12 JSON Schema of the serialized resolve output.
#[must_use]
pub fn resolve_output_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<ResolveConversationOutput>()
}
