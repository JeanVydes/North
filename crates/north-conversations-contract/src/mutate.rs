//! Rename, fork, revert and delete wire DTOs.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{ConversationReceiptWire, MessageBoundaryWire};

/// Wire request for `north.conversations.rename`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenameConversationInput {
    /// Conversation identifier.
    pub conversation: String,
    /// New effective name.
    pub name: String,
}

/// Wire response for `north.conversations.rename`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenameConversationOutput {
    /// Committed modification receipt.
    pub receipt: ConversationReceiptWire,
}

/// Wire request for `north.conversations.fork`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForkConversationInput {
    /// Source conversation identifier.
    pub conversation: String,
    /// Segment containing the message to fork from.
    pub segment: String,
    /// Stable item identity of the message to fork from.
    pub item: String,
    /// Whether the selected message is included.
    pub boundary: MessageBoundaryWire,
    /// Name of the new independent conversation.
    pub name: String,
}

/// Wire response for `north.conversations.fork`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForkConversationOutput {
    /// Identifier of the new conversation.
    pub conversation: String,
    /// Committed modification receipt.
    pub receipt: ConversationReceiptWire,
}

/// Wire request for `north.conversations.revert`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RevertConversationInput {
    /// Conversation identifier.
    pub conversation: String,
    /// Content revision the caller composed against.
    pub expected_content_revision: u64,
    /// Segment containing the message to revert to.
    pub segment: String,
    /// Stable item identity of the message to revert to.
    pub item: String,
    /// Whether the selected message is included.
    pub boundary: MessageBoundaryWire,
}

/// Wire response for `north.conversations.revert`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RevertConversationOutput {
    /// Committed modification receipt.
    pub receipt: ConversationReceiptWire,
}

/// Wire request for `north.conversations.delete`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteConversationInput {
    /// Conversation identifier.
    pub conversation: String,
    /// Content revision the caller composed against.
    pub expected_content_revision: u64,
}

/// Wire response for `north.conversations.delete`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteConversationOutput {
    /// Deleted conversation identifier.
    pub conversation: String,
}

/// Draft 2020-12 JSON Schema of the rename input.
#[must_use]
pub fn rename_input_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<RenameConversationInput>()
}

/// Draft 2020-12 JSON Schema of the serialized rename output.
#[must_use]
pub fn rename_output_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<RenameConversationOutput>()
}

/// Draft 2020-12 JSON Schema of the fork input.
#[must_use]
pub fn fork_input_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<ForkConversationInput>()
}

/// Draft 2020-12 JSON Schema of the serialized fork output.
#[must_use]
pub fn fork_output_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<ForkConversationOutput>()
}

/// Draft 2020-12 JSON Schema of the revert input.
#[must_use]
pub fn revert_input_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<RevertConversationInput>()
}

/// Draft 2020-12 JSON Schema of the serialized revert output.
#[must_use]
pub fn revert_output_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<RevertConversationOutput>()
}

/// Draft 2020-12 JSON Schema of the delete input.
#[must_use]
pub fn delete_input_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<DeleteConversationInput>()
}

/// Draft 2020-12 JSON Schema of the serialized delete output.
#[must_use]
pub fn delete_output_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<DeleteConversationOutput>()
}
