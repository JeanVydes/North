//! Live streaming execution state and collapsible reasoning summaries.

/// High-level execution phase shown in status/spinner indicators.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExecutionPhaseView {
    /// Preparing request / discovering tools.
    #[default]
    Preparing,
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
            Self::Inferring => "streaming",
            Self::ExecutingTools => "tools",
            Self::Retrying => "retrying",
            Self::Cancelling => "cancelling",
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
    /// Collapsed by default; toggled via keyboard.
    pub expanded: bool,
}

/// Active in-flight execution reconciled from `ObservationEvent` pages.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActiveExecutionState {
    /// Host loop execution identifier.
    pub execution_id: String,
    /// Current lifecycle phase.
    pub phase: ExecutionPhaseView,
    /// Provisional text streamed so far (ordered by part index).
    pub text: String,
    /// Exposed provisional reasoning blocks (collapsed by default).
    pub reasoning: Vec<ReasoningBlock>,
    /// Last observation cursor acknowledged locally.
    pub cursor: Option<u64>,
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
            cursor: None,
        }
    }

    /// Appends one provisional text chunk.
    pub fn push_text_delta(&mut self, delta: &str) {
        self.phase = ExecutionPhaseView::Inferring;
        self.text.push_str(delta);
    }

    /// Appends one exposed reasoning summary chunk (collapsed by default).
    pub fn push_reasoning_delta(&mut self, index: u32, delta: &str) {
        self.phase = ExecutionPhaseView::Inferring;
        if let Some(block) = self.reasoning.iter_mut().find(|b| b.index == index) {
            block.text.push_str(delta);
        } else {
            self.reasoning.push(ReasoningBlock {
                index,
                text: delta.to_owned(),
                expanded: false,
            });
        }
    }
}
