//! `CallId`-correlated tool cards (`read`, `edit`, `write`, `shell`) and background jobs.

/// Lifecycle status of one tool call card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolCardStatus {
    /// Streamed tool call started, awaiting execution.
    Started,
    /// Currently executing / streaming output.
    Running,
    /// Settled normally.
    Completed,
    /// Settled with an error.
    Failed,
    /// Cancelled or interrupted.
    Cancelled,
    /// Authorization revoked before disclosure.
    DisclosureDenied,
    /// Never started due to cancellation or budget.
    NotExecuted,
}

impl ToolCardStatus {
    /// Compact badge label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Started => "queued",
            Self::Running => "running",
            Self::Completed => "ok",
            Self::Failed => "error",
            Self::Cancelled => "cancelled",
            Self::DisclosureDenied => "denied",
            Self::NotExecuted => "skipped",
        }
    }
}

/// One streamed stdout/stderr chunk attached to a tool card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolStreamLine {
    /// `true` when emitted on stderr.
    pub is_stderr: bool,
    /// Output text chunk.
    pub text: String,
}

/// State of one `CallId`-correlated tool card in the transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCardState {
    /// Native `CallId` correlation key.
    pub call_id: String,
    /// Tool name (`read`, `edit`, `write`, `shell`, etc.).
    pub name: String,
    /// Optional concise summary (path, command, query).
    pub summary: String,
    /// Lifecycle status.
    pub status: ToolCardStatus,
    /// Optional execution duration reported by `ToolSettled.duration_ms`.
    pub duration_ms: Option<u64>,
    /// Bounded streamed output lines (stdout/stderr).
    pub output: Vec<ToolStreamLine>,
    /// Optional old text for `edit` diff overlay.
    pub old_text: Option<String>,
    /// Optional new text for `edit` diff overlay.
    pub new_text: Option<String>,
    /// Optional background job ID returned by `north.shell`.
    pub job_id: Option<String>,
    /// Whether this card is expanded in the transcript.
    pub expanded: bool,
}

impl ToolCardState {
    /// Creates a new tool card in `Started` state.
    #[must_use]
    pub fn new(call_id: String, name: String) -> Self {
        Self {
            call_id,
            name,
            summary: String::new(),
            status: ToolCardStatus::Started,
            duration_ms: None,
            output: Vec::new(),
            old_text: None,
            new_text: None,
            job_id: None,
            expanded: false,
        }
    }

    /// Appends one bounded output line (retaining at most 200 lines per card).
    pub fn push_output(&mut self, is_stderr: bool, text: String) {
        self.status = ToolCardStatus::Running;
        if self.output.len() >= 200 {
            let _ = self.output.remove(0);
        }
        self.output.push(ToolStreamLine { is_stderr, text });
    }
}

/// Summary of one background shell job from `north.shell.query`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundJobView {
    /// Stable shell job identifier.
    pub job_id: String,
    /// Originating `CallId`, when correlated.
    pub call_id: Option<String>,
    /// Bounded command text.
    pub command: String,
    /// Job status string (`running`, `completed`, `failed`, etc.).
    pub status: String,
    /// Whether this job uses PTY mode.
    pub is_pty: bool,
}
