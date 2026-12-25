//! Creation and listing wire DTOs.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ConversationWire;

/// Wire request for `north.conversations.create`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateConversationInput {
    /// Name of the new conversation.
    pub name: String,
}

/// Wire response for `north.conversations.create`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateConversationOutput {
    /// New conversation identifier.
    pub conversation: String,
    /// Effective conversation name.
    pub name: String,
}

/// Wire request for `north.conversations.list`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListConversationsInput {
    /// Resume after this conversation identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// Maximum conversations to return, 1..=256 (default 64).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// Wire response for `north.conversations.list`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListConversationsOutput {
    /// Listed conversations in identity order.
    pub conversations: Vec<ConversationWire>,
    /// Resume token for the next page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// Draft 2020-12 JSON Schema of the create input.
#[must_use]
pub fn create_input_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<CreateConversationInput>()
}

/// Draft 2020-12 JSON Schema of the serialized create output.
#[must_use]
pub fn create_output_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<CreateConversationOutput>()
}

/// Draft 2020-12 JSON Schema of the list input.
#[must_use]
pub fn list_input_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<ListConversationsInput>()
}

/// Draft 2020-12 JSON Schema of the serialized list output.
#[must_use]
pub fn list_output_schema() -> schemars::Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<ListConversationsOutput>()
}
