//! Live streaming execution state and collapsible reasoning summaries.

use std::time::Instant;

/// High-level execution phase shown in status/spinner indicators.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExecutionPhaseView {
    /// Preparing request / discovering tools.
    #[default]
    Preparing,
    /// Streaming reasoning/thinking tokens.
    Thinking,
    /// Streaming model output.
    Inferring,
    /// Running tool calls.
    ExecutingTools,
    /// Retrying a transient provider failure.
    Retrying,
    /// Cancelling the active execution.
    Cancelling,
}

impl ExecutionPhaseView {
    /// Short lowercase display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::Thinking => "thinking",
            Self::Inferring => "streaming",
            Self::ExecutingTools => "tools",
            Self::Retrying => "retrying",
            Self::Cancelling => "cancelling",
        }
    }

    /// Maps a host observation phase string to a [`ExecutionPhaseView`].
    #[must_use]
    pub fn from_wire(phase: &str) -> Self {
        match phase.to_ascii_lowercase().as_str() {
            "thinking" | "reasoning" => Self::Thinking,
            "inferring" | "streaming" | "generating" => Self::Inferring,
            "executing-tools" | "executing_tools" | "tools" | "tool" => Self::ExecutingTools,
            "retrying" | "retry-waiting" | "retry_waiting" => Self::Retrying,
            "cancelling" | "canceling" => Self::Cancelling,
            _ => Self::Preparing,
        }
    }
}

/// One exposed reasoning summary block (collapsed by default).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReasoningBlock {
    /// Native part index inside the response.
    pub index: u32,
    /// Exposed summary text (redacted chunks never enter this buffer).
    pub text: String,
    /// `true` when the provider emitted a summary rather than full reasoning text.
    pub is_summary: bool,
    /// Collapsed by default; toggled via keyboard (`Ctrl+R` / click).
    pub expanded: bool,
}

/// One chronological step emitted during an in-flight turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveStep {
    /// Exposed reasoning summary block indexed by [`ReasoningBlock::index`].
    Reasoning(u32),
    /// Provisional assistant text segment.
    Text(String),
    /// Tool call card referenced by `CallId`.
    Tool(String),
}

/// Active in-flight execution reconciled from `ObservationEvent` pages.
#[derive(Clone, Debug)]
pub struct ActiveExecutionState {
    /// Host loop execution identifier.
    pub execution_id: String,
    /// Current lifecycle phase.
    pub phase: ExecutionPhaseView,
    /// Provisional text streamed so far (ordered by part index).
    pub text: String,
    /// Exposed provisional reasoning blocks (collapsed by default).
    pub reasoning: Vec<ReasoningBlock>,
    /// Chronological timeline of live reasoning, text, and tool steps.
    pub steps: Vec<LiveStep>,
    /// Last observation cursor acknowledged locally.
    pub cursor: Option<u64>,
    /// Most recent transient retry reason observed during this execution.
    pub last_retry_reason: Option<String>,
    /// Consecutive transient observation failures for this execution slot.
    pub observe_errors: u8,
    /// Monotonic start instant used for live elapsed timers.
    pub started_at: Instant,
}

impl PartialEq for ActiveExecutionState {
    fn eq(&self, other: &Self) -> bool {
        self.execution_id == other.execution_id
            && self.phase == other.phase
            && self.text == other.text
            && self.reasoning == other.reasoning
            && self.steps == other.steps
            && self.cursor == other.cursor
            && self.last_retry_reason == other.last_retry_reason
    }
}

impl Eq for ActiveExecutionState {}

impl Default for ActiveExecutionState {
    fn default() -> Self {
        Self::new(String::new())
    }
}

impl ActiveExecutionState {
    /// Creates an empty streaming buffer for `execution_id`.
    #[must_use]
    pub fn new(execution_id: String) -> Self {
        Self {
            execution_id,
            phase: ExecutionPhaseView::Preparing,
            text: String::new(),
            reasoning: Vec::new(),
            steps: Vec::new(),
            cursor: None,
            last_retry_reason: None,
            observe_errors: 0,
            started_at: Instant::now(),
        }
    }

    /// Elapsed seconds since this execution started, formatted cleanly.
    #[must_use]
    pub fn elapsed_label(&self) -> String {
        let secs = self.started_at.elapsed().as_secs_f32();
        if secs < 60.0 {
            format!("{secs:.1}s")
        } else {
            let total = self.started_at.elapsed().as_secs();
            format!("{}m{}s", total / 60, total % 60)
        }
    }

    /// Appends one provisional text chunk.
    pub fn push_text_delta(&mut self, delta: &str) {
        self.phase = ExecutionPhaseView::Inferring;
        self.text.push_str(delta);
        if let Some(LiveStep::Text(buf)) = self.steps.last_mut() {
            buf.push_str(delta);
        } else {
            self.steps.push(LiveStep::Text(delta.to_owned()));
        }
    }

    /// Appends one exposed reasoning summary chunk (collapsed by default).
    pub fn push_reasoning_delta(&mut self, index: u32, delta: &str) {
        self.push_reasoning_delta_with_default(index, delta, false);
    }

    /// Appends one exposed reasoning summary chunk using `default_expanded` for new blocks.
    pub fn push_reasoning_delta_with_default(
        &mut self,
        index: u32,
        delta: &str,
        default_expanded: bool,
    ) {
        if self.text.is_empty() {
            self.phase = ExecutionPhaseView::Thinking;
        }
        if let Some(block) = self.reasoning.iter_mut().find(|b| b.index == index) {
            block.text.push_str(delta);
        } else {
            self.reasoning.push(ReasoningBlock {
                index,
                text: delta.to_owned(),
                is_summary: false,
                expanded: default_expanded,
            });
        }
        if !self
            .steps
            .iter()
            .any(|s| matches!(s, LiveStep::Reasoning(i) if *i == index))
        {
            self.steps.push(LiveStep::Reasoning(index));
        }
    }

    /// Records a tool call at its exact chronological position in the live turn.
    pub fn record_tool_call(&mut self, call_id: &str) {
        if !self
            .steps
            .iter()
            .any(|s| matches!(s, LiveStep::Tool(id) if id == call_id))
        {
            self.steps.push(LiveStep::Tool(call_id.to_owned()));
        }
    }
}
