//! Transcript entry model enforcing strict provenance visibility rules.

use super::execution::ReasoningBlock;

/// Provenance visibility mirroring `north_conversations::ExtensionVisibility`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MessageVisibility {
    /// Shown in the main transcript (`User`, `Model`, `Extension { UserVisible }`).
    #[default]
    UserVisible,
    /// Shown only in the compact activity indicator.
    ActivityOnly,
    /// Never displayed in the main transcript.
    Internal,
}

/// Author/source role displayed on a transcript entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranscriptRole {
    /// Human user message.
    User,
    /// Assistant/model response.
    Assistant,
    /// Inline tool call card positioned chronologically inside the transcript.
    Tool,
    /// Visible extension notification (e.g., completed shell job).
    Extension,
    /// Local REPL system/compaction notice.
    System,
}

/// One finalized entry in the REPL transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscriptEntry {
    /// Stable entry ID (or local sequence string).
    pub id: String,
    /// Visual role.
    pub role: TranscriptRole,
    /// Effective provenance visibility.
    pub visibility: MessageVisibility,
    /// Rendered message text.
    pub text: String,
    /// Optional attached reasoning blocks (collapsed by default).
    pub reasoning: Vec<ReasoningBlock>,
    /// Optional tool `CallId`s associated with this turn.
    pub tool_call_ids: Vec<String>,
}
