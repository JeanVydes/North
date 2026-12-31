//! Typed wrappers for `north.compaction.{compact,status}@0.1.0`.

use super::connection::{ReplClient, ReplClientError};
use super::wire::EmptyInput;
use super::wire_events::{CompactionResult, CompactionStatusWire};
use serde::Serialize;

#[derive(Serialize)]
struct CompactInput<'a> {
    conversation: &'a str,
}

impl ReplClient {
    /// Triggers compaction on `conversation` via `north.compaction.compact@0.1.0`.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    pub async fn compact_conversation(
        &mut self,
        conversation: &str,
    ) -> Result<CompactionResult, ReplClientError> {
        self.invoke_sync(
            "north.compaction.compact",
            "0.1.0",
            CompactInput { conversation },
        )
        .await
    }

    /// Reads total applied compaction count via `north.compaction.status@0.1.0`.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on failure or denial.
    pub async fn compaction_status(&mut self) -> Result<u64, ReplClientError> {
        let out: CompactionStatusWire = self
            .invoke_sync("north.compaction.status", "0.1.0", EmptyInput {})
            .await?;
        Ok(out.compactions_applied)
    }
}
