//! Session, conversation, and compaction state.

/// Connection and attachment lifecycle status.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SessionStatus {
    /// Not yet connected to the daemon.
    #[default]
    Disconnected,
    /// Opening WebSocket / negotiating RAEP.
    Connecting,
    /// Attached to an active North session.
    Connected,
    /// Real protocol/policy denial surfaced cleanly (no fake fallback).
    Denied(String),
    /// Disconnected due to transport or server error.
    Error(String),
}

/// Last compaction outcome displayed in the transcript/status bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompactionNotice {
    /// Compaction committed to the conversation.
    Applied {
        /// Optional summary or status detail.
        detail: String,
    },
    /// Compaction candidate prepared but awaiting commit.
    Prepared {
        /// Detail text.
        detail: String,
    },
    /// Host reported `ContextCompacted` during an execution.
    ContextCompacted {
        /// Detail text.
        detail: String,
    },
}

/// Active session and conversation identifiers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConversationState {
    /// Active connection status.
    pub status: SessionStatus,
    /// Attached RAEP session identifier.
    pub session_id: Option<String>,
    /// Active conversation identifier.
    pub conversation_id: Option<String>,
    /// Human-readable server endpoint URL.
    pub endpoint: Option<String>,
    /// Total applied compactions reported by `north.compaction.status`.
    pub compactions_applied: u64,
    /// Most recent compaction notice.
    pub last_compaction: Option<CompactionNotice>,
}
