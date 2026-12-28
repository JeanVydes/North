//! Client-side state model for North's official interactive REPL.

mod attachments;
mod context;
mod conversation;
mod execution;
mod tools;
mod transcript;

pub use attachments::{
    AttachmentItem, AttachmentStage, AttachmentValidationError, MAX_ATTACHMENT_BYTES,
    MAX_ATTACHMENTS, detect_mime, stage_attachment,
};
pub use context::{BudgetConfidenceView, ContextBudgetState};
pub use conversation::{CompactionNotice, ConversationState, SessionStatus};
pub use execution::{ActiveExecutionState, ExecutionPhaseView, ReasoningBlock};
pub use tools::{BackgroundJobView, ToolCardState, ToolCardStatus, ToolStreamLine};
pub use transcript::{MessageVisibility, TranscriptEntry, TranscriptRole};

use crate::repl::command::Suggestion;
use crate::repl::config::ReplConfig;
use crate::repl::precedence::{CatalogSnapshot, PrecedenceLayers};
use std::collections::BTreeMap;

/// Active modal/overlay displayed above the transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActiveOverlay {
    /// No overlay open.
    None,
    /// Slash command palette open.
    Palette {
        /// Current filter query.
        query: String,
        /// Highlighted row index.
        selected: usize,
    },
    /// Help reference overlay open.
    Help,
    /// Diff viewer overlay open for a tool edit.
    Diff {
        /// File path or title.
        title: String,
        /// Old text before edit.
        old_text: String,
        /// New text after edit.
        new_text: String,
        /// Side-by-side vs unified mode.
        split: bool,
    },
    /// Modal confirmation or error dialog.
    Notice {
        /// Dialog title.
        title: String,
        /// Dialog body.
        message: String,
    },
}

/// Complete representation-independent REPL state rendered purely by `repl::ui`.
#[derive(Clone, Debug)]
pub struct ReplState {
    /// Loaded and live-mutated configuration.
    pub config: ReplConfig,
    /// Effective selection layers.
    pub layers: PrecedenceLayers,
    /// Latest catalog snapshot from `north.agent-loop.catalog@0.1.0`.
    pub catalog: Option<CatalogSnapshot>,
    /// Active session/conversation metadata.
    pub conversation: ConversationState,
    /// Ordered visible transcript entries.
    pub transcript: Vec<TranscriptEntry>,
    /// Active streaming execution state, when running.
    pub execution: Option<ActiveExecutionState>,
    /// Correlated tool cards indexed by `CallId`.
    pub tools: BTreeMap<String, ToolCardState>,
    /// Tracked background shell jobs from `north.shell.query`.
    pub shell_jobs: Vec<BackgroundJobView>,
    /// Latest context token budget observation.
    pub budget: ContextBudgetState,
    /// Staged multimodal attachments awaiting send.
    pub attachments: Vec<AttachmentItem>,
    /// Current composer buffer.
    pub composer: String,
    /// Current live suggestions derived from composer text.
    pub suggestions: Vec<Suggestion>,
    /// Selected suggestion index.
    pub selected_suggestion: usize,
    /// Transcript scroll offset (lines from bottom; `0` follows latest).
    pub scroll_from_bottom: usize,
    /// Compact activity line (updated by `ActivityOnly` notices).
    pub activity_line: Option<String>,
    /// Active transient toast message.
    pub toast: Option<String>,
    /// Active modal overlay.
    pub overlay: ActiveOverlay,
    /// Known session IDs observed during this run (for `/session` completion).
    pub known_sessions: Vec<String>,
    /// Whether the event loop should exit cleanly.
    pub should_exit: bool,
}

impl ReplState {
    /// Creates an initial empty REPL state from loaded configuration.
    #[must_use]
    pub fn new(config: ReplConfig) -> Self {
        let layers = PrecedenceLayers {
            agent_config: config.session.default_agent.clone(),
            model_config: match (
                config.model.default_binding.as_ref(),
                config.model.default_provider.as_ref(),
                config.model.default_model.as_ref(),
            ) {
                (Some(alias), _, _) => Some(crate::repl::precedence::ModelSelector::Binding(
                    alias.clone(),
                )),
                (None, Some(provider), Some(model)) => {
                    Some(crate::repl::precedence::ModelSelector::ProviderModel {
                        provider: provider.clone(),
                        model: model.clone(),
                    })
                }
                _ => None,
            },
            effort_config: config
                .reasoning
                .default_effort
                .as_deref()
                .and_then(crate::repl::precedence::EffortSpec::parse),
            ..PrecedenceLayers::default()
        };
        Self {
            config,
            layers,
            catalog: None,
            conversation: ConversationState::default(),
            transcript: Vec::new(),
            execution: None,
            tools: BTreeMap::new(),
            shell_jobs: Vec::new(),
            budget: ContextBudgetState::default(),
            attachments: Vec::new(),
            composer: String::new(),
            suggestions: Vec::new(),
            selected_suggestion: 0,
            scroll_from_bottom: 0,
            activity_line: None,
            toast: None,
            overlay: ActiveOverlay::None,
            known_sessions: Vec::new(),
            should_exit: false,
        }
    }

    /// Appends a transcript entry only when provenance visibility allows main display.
    ///
    /// - `UserVisible`: added to `transcript`.
    /// - `ActivityOnly`: updates `activity_line`, never pollutes `transcript`.
    /// - `Internal`: ignored completely.
    pub fn push_entry(&mut self, entry: TranscriptEntry) {
        match entry.visibility {
            MessageVisibility::UserVisible => self.transcript.push(entry),
            MessageVisibility::ActivityOnly => {
                self.activity_line = Some(entry.text);
            }
            MessageVisibility::Internal => {}
        }
    }

    /// Toggles collapsed/expanded state on the latest reasoning block.
    pub fn toggle_latest_reasoning(&mut self) -> bool {
        if let Some(exec) = &mut self.execution
            && let Some(block) = exec.reasoning.last_mut()
        {
            block.expanded = !block.expanded;
            return true;
        }
        for entry in self.transcript.iter_mut().rev() {
            if let Some(block) = entry.reasoning.last_mut() {
                block.expanded = !block.expanded;
                return true;
            }
        }
        false
    }
}
