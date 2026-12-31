//! Typed observation, compaction, and shell query wire DTOs matching host contracts byte-for-byte.

use serde::Deserialize;

/// Wire response for `north.agent-loop.execute@0.3.0` (`run` / `await`).
#[derive(Clone, Debug, Deserialize)]
pub struct RunOutcomeWire {
    /// Execution ID.
    pub execution: String,
    /// Terminal classification.
    pub termination: String,
}

/// Wire response for `north.agent-loop.execute@0.3.0` (`observe`).
#[derive(Clone, Debug, Deserialize)]
pub struct ObservePageWire {
    /// Execution ID.
    pub execution: String,
    /// Known terminal reason once settled.
    #[serde(default)]
    pub termination: Option<String>,
    /// Next cursor for subsequent observation pages.
    #[serde(default)]
    pub next_cursor: Option<u64>,
    /// `true` when older observation events rolled off before `after`.
    #[serde(default)]
    pub gap: bool,
    /// Sequenced observation events.
    #[serde(default)]
    pub events: Vec<ObservedEventWire>,
}

/// One sequenced event entry in `ObservePageWire`.
#[derive(Clone, Debug, Deserialize)]
pub struct ObservedEventWire {
    /// Monotonic event cursor.
    pub cursor: u64,
    /// Flattened typed event variant.
    #[serde(flatten)]
    pub event: LoopEventWire,
}

/// Subset of `north.agent-loop.execute@0.3.0` observation events rendered by the REPL.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum LoopEventWire {
    /// Execution phase transition.
    PhaseChanged {
        /// Phase name string.
        #[serde(default)]
        phase: String,
    },
    /// Provisional text delta.
    ProvisionalTextDelta {
        /// Text chunk.
        text: String,
    },
    /// Exposed provisional reasoning delta.
    ProvisionalReasoningDelta {
        /// Part index.
        index: u32,
        /// Reasoning chunk.
        text: String,
    },
    /// Model began streaming a tool call.
    ProvisionalToolCallStarted {
        /// Call ID.
        call_id: String,
        /// Tool name.
        name: String,
    },
    /// Committed tool call started running.
    ToolStarted {
        /// Call ID.
        call_id: String,
        /// Tool name.
        name: String,
    },
    /// Bounded tool stream progress.
    ToolProgress {
        /// Call ID.
        call_id: String,
        /// Stream name (`stdout`/`stderr`).
        #[serde(default)]
        stream: Option<String>,
        /// Progress chunk text.
        #[serde(default)]
        message: String,
    },
    /// Tool settled with status and duration.
    ToolSettled {
        /// Call ID.
        call_id: String,
        /// Settlement status name.
        #[serde(default)]
        status: String,
        /// Execution duration in milliseconds.
        #[serde(default)]
        duration_ms: Option<u64>,
    },
    /// Updated context token budget.
    ContextBudgetUpdated {
        /// Used tokens, when known.
        used_tokens: Option<u64>,
        /// Optional token limit.
        limit_tokens: Option<u64>,
        /// Optional remaining tokens.
        remaining_tokens: Option<u64>,
        /// Optional percentage (`0..=100+`).
        percent_used: Option<u16>,
        /// Confidence string (`exact`, `estimated`, `unavailable`).
        confidence: String,
        /// Event source.
        source: String,
    },
    /// Context compacted marker.
    ContextCompacted {
        /// Compaction strategy name.
        #[serde(default)]
        strategy: String,
    },
    /// A transient inference failure was scheduled for retry.
    RetryScheduled {
        /// Retry ordinal.
        #[serde(default)]
        retry_attempt: u32,
        /// Bounded wait in milliseconds.
        #[serde(default)]
        delay_ms: u64,
        /// Typed retry reason name.
        #[serde(default)]
        reason: String,
    },
    /// A scheduled retry attempt began.
    RetryStarted {
        /// Retry ordinal.
        #[serde(default)]
        retry_attempt: u32,
    },
    /// One canonical message committed to the conversation store.
    MessageCommitted {},
    /// Terminal event carrying the final run outcome.
    Terminal {
        /// Final run outcome.
        outcome: RunOutcomeWire,
    },
    /// Any other observation variant ignored by the REPL viewport.
    #[serde(other)]
    Other,
}

/// Wire response for `north.compaction.compact@0.1.0`.
#[derive(Clone, Debug, Deserialize)]
pub struct CompactionResult {
    /// Status string (`applied`, `prepared`, `skipped`, etc.).
    pub status: String,
}

/// Wire response for `north.compaction.status@0.1.0`.
#[derive(Clone, Debug, Deserialize)]
pub(super) struct CompactionStatusWire {
    pub(super) compactions_applied: u64,
}

/// Wire response for `north.shell.query@0.1.0`.
#[derive(Clone, Debug, Deserialize)]
pub struct ShellQueryResponse {
    /// Returned shell job summaries.
    #[serde(default)]
    pub jobs: Vec<ShellJobWire>,
}

/// One shell job summary from `north.shell.query@0.1.0`.
#[derive(Clone, Debug, Deserialize)]
pub struct ShellJobWire {
    /// Job ID.
    pub job_id: String,
    /// Optional correlated `CallId`.
    #[serde(default)]
    pub call_id: Option<String>,
    /// Bounded command text.
    #[serde(default)]
    pub command: String,
    /// Lifecycle phase string.
    #[serde(default)]
    pub phase: String,
    /// Execution mode (`pipes` / `pty`).
    #[serde(default)]
    pub mode: Option<String>,
}
