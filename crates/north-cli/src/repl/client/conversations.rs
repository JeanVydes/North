//! Typed wrappers for `north.conversations.{create,list,read}@0.2.0`.

use super::connection::{ReplClient, ReplClientError};
use super::wire::{
    CreateConversationInput, CreatedConversationWire, ListConversationsInput,
    ListedConversationsWire, ProvenanceWire, ReadConversationInput, ReadConversationWire,
    VisibilityWire,
};
use crate::repl::state::{MessageVisibility, TranscriptEntry, TranscriptRole};
use norte_core::{Part, Role};

impl ReplClient {
    /// Creates a new conversation via `north.conversations.create@0.2.0`.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    pub async fn create_conversation(&mut self, name: &str) -> Result<String, ReplClientError> {
        let out: CreatedConversationWire = self
            .invoke_sync(
                "north.conversations.create",
                "0.2.0",
                CreateConversationInput { name },
            )
            .await?;
        Ok(out.conversation)
    }

    /// Lists existing conversation IDs via `north.conversations.list@0.2.0`.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    pub async fn list_conversations(&mut self) -> Result<Vec<String>, ReplClientError> {
        let out: ListedConversationsWire = self
            .invoke_sync(
                "north.conversations.list",
                "0.2.0",
                ListConversationsInput {
                    after: None,
                    limit: 64,
                },
            )
            .await?;
        Ok(out
            .conversations
            .into_iter()
            .map(|c| c.conversation)
            .collect())
    }

    /// Reads committed entries via `north.conversations.read@0.2.0`, preserving visibility rules.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    pub async fn read_conversation(
        &mut self,
        conversation: &str,
    ) -> Result<Vec<TranscriptEntry>, ReplClientError> {
        let out: ReadConversationWire = self
            .invoke_sync(
                "north.conversations.read",
                "0.2.0",
                ReadConversationInput { conversation },
            )
            .await?;
        let mut entries = Vec::with_capacity(out.entries.len());
        for entry in out.entries {
            let (role, visibility) = match entry.provenance {
                ProvenanceWire::User => (TranscriptRole::User, MessageVisibility::UserVisible),
                ProvenanceWire::Model => {
                    (TranscriptRole::Assistant, MessageVisibility::UserVisible)
                }
                ProvenanceWire::Extension { visibility, .. } => {
                    let vis = match visibility {
                        VisibilityWire::UserVisible => MessageVisibility::UserVisible,
                        VisibilityWire::ActivityOnly => MessageVisibility::ActivityOnly,
                        VisibilityWire::Internal => MessageVisibility::Internal,
                    };
                    (TranscriptRole::Extension, vis)
                }
                ProvenanceWire::Other => {
                    let role = match entry.message.role {
                        Role::User => TranscriptRole::User,
                        Role::Assistant => TranscriptRole::Assistant,
                        _ => TranscriptRole::System,
                    };
                    (role, MessageVisibility::Internal)
                }
            };
            let mut text = String::new();
            for part in entry.message.parts {
                if let Part::Text(t) = part {
                    text.push_str(&t.text);
                }
            }
            if !text.is_empty() {
                entries.push(TranscriptEntry {
                    id: format!("seq-{}", entry.sequence),
                    role,
                    visibility,
                    text,
                    reasoning: Vec::new(),
                    tool_call_ids: Vec::new(),
                });
            }
        }
        Ok(entries)
    }
}
