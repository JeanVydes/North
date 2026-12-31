//! Client-side state model for North's official interactive REPL.

mod actions;
mod attachments;
mod attachments_mime;
mod attachments_verify;
mod composer;
mod context;
mod conversation;
mod draft;
mod draft_edit;
mod draft_nav;
mod draft_view;
mod execution;
mod tab;
mod tabs;
mod tools;
mod transcript;

pub use attachments::{
    AttachmentItem, AttachmentSource, AttachmentStage, AttachmentValidationError,
    MAX_ATTACHMENT_BYTES, MAX_ATTACHMENTS, stage_attachment, stage_attachment_bytes,
};
pub use attachments_mime::{
    detect_mime, detect_mime_from_bytes, detect_mime_with_path, validate_attachments_for_binding,
};
pub use attachments_verify::{
    VerifiedAttachmentPayload, prepare_attachments_for_upload, stage_attachment_file,
    verify_attachment_payload,
};
pub use context::{BudgetConfidenceView, ContextBudgetState};
pub use conversation::{CompactionNotice, ConversationState, SessionStatus};
pub use draft::{
    ChipKind, ChipSpan, ComposerChip, ComposerDraft, DraftSegment, MAX_UNDO_HISTORY,
    SubmissionPart, TEXT_CHIP_THRESHOLD,
};
pub use execution::{ActiveExecutionState, ExecutionPhaseView, LiveStep, ReasoningBlock};
pub use tab::{ConversationSummary, ConversationTab};
pub use tools::{BackgroundJobView, ToolCardState, ToolCardStatus, ToolStreamLine};
pub use transcript::{MessageVisibility, TranscriptEntry, TranscriptRole};

use crate::repl::command::Suggestion;
use crate::repl::config::ReplConfig;
use crate::repl::precedence::{CatalogSnapshot, PrecedenceLayers};
use std::collections::BTreeMap;
use std::time::Instant;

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
    /// Interactive session switcher modal open.
    Sessions {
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
#[allow(clippy::struct_excessive_bools, reason = "independent UI toggle flags")]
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
    /// Client-local `System` notices `(server_entry_count, entry)` preserved across sync.
    pub local_notices: Vec<(usize, TranscriptEntry)>,
    /// Number of server entries suppressed locally by `/clear`.
    pub cleared_server_entries: usize,
    /// Active streaming execution state, when running.
    pub execution: Option<ActiveExecutionState>,
    /// Correlated tool cards indexed by `CallId`.
    pub tools: BTreeMap<String, ToolCardState>,
    /// Chronological insertion order of tool `CallId`s.
    pub tool_order: Vec<String>,
    /// Latest rendered mouse hit-test map and composer cursor coordinates.
    pub hit_map: crate::repl::ui::UiHitMap,
    /// Tracked background shell jobs from `north.shell.query`.
    pub shell_jobs: Vec<BackgroundJobView>,
    /// Latest context token budget observation.
    pub budget: ContextBudgetState,
    /// Staged multimodal attachments awaiting send.
    pub attachments: Vec<AttachmentItem>,
    /// Uploaded temporary session blob hex IDs queued for best-effort server release.
    pub pending_blob_releases: Vec<String>,
    /// Visual-only composer draft model with atomic chips, selection, and undo/redo.
    pub draft: ComposerDraft,
    /// Current composer buffer.
    pub composer: String,
    /// Byte offset of the editing cursor inside [`Self::composer`].
    pub composer_cursor: usize,
    /// Whether the collapsible side inspector rail is shown on wide terminals.
    pub show_rail: bool,
    /// Text queued for OSC 52 clipboard output (set by `/copy` command).
    pub pending_copy: Option<String>,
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
    /// Timestamp when the current toast was set (for auto-dismiss).
    pub toast_set_at: Option<Instant>,
    /// Active modal overlay.
    pub overlay: ActiveOverlay,
    /// Known session IDs observed during this run (for `/session` completion).
    pub known_sessions: Vec<String>,
    /// All persisted conversations discovered via `north.conversations.list@0.2.0`.
    pub known_conversations: Vec<ConversationSummary>,
    /// Open conversation tabs for concurrent multi-session streaming.
    pub tabs: Vec<ConversationTab>,
    /// Index of the currently focused tab in [`Self::tabs`].
    pub active_tab: usize,
    /// Prompt history for `Up`/`Down` recall.
    pub input_history: Vec<String>,
    /// Current cursor inside `input_history` (`None` when editing fresh draft).
    pub history_cursor: Option<usize>,
    /// Timestamp of the last idle `Ctrl+C` press for double-press exit.
    pub last_ctrl_c: Option<Instant>,
    /// Animation tick counter for smooth spinner/pulse frames.
    pub anim_frame: usize,
    /// When `true`, newly created tool cards start expanded automatically.
    pub tools_expanded_default: bool,
    /// When `true`, newly created thinking blocks start expanded automatically.
    pub reasoning_expanded_default: bool,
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
            local_notices: Vec::new(),
            cleared_server_entries: 0,
            execution: None,
            tools: BTreeMap::new(),
            tool_order: Vec::new(),
            hit_map: crate::repl::ui::UiHitMap::default(),
            shell_jobs: Vec::new(),
            budget: ContextBudgetState::default(),
            attachments: Vec::new(),
            pending_blob_releases: Vec::new(),
            draft: ComposerDraft::new(),
            composer: String::new(),
            composer_cursor: 0,
            show_rail: true,
            pending_copy: None,
            suggestions: Vec::new(),
            selected_suggestion: 0,
            scroll_from_bottom: 0,
            activity_line: None,
            toast: None,
            toast_set_at: None,
            overlay: ActiveOverlay::None,
            known_sessions: Vec::new(),
            known_conversations: Vec::new(),
            tabs: Vec::new(),
            active_tab: 0,
            input_history: Vec::new(),
            history_cursor: None,
            last_ctrl_c: None,
            anim_frame: 0,
            tools_expanded_default: false,
            reasoning_expanded_default: false,
            should_exit: false,
        }
    }

    /// Sets a transient toast notification and stamps its creation time.
    pub fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some(msg.into());
        self.toast_set_at = Some(Instant::now());
    }

    /// Records a submitted line into bounded prompt history.
    pub fn record_history(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.input_history.last().map(String::as_str) != Some(trimmed) {
            if self.input_history.len() >= 100 {
                let _ = self.input_history.remove(0);
            }
            self.input_history.push(trimmed.to_owned());
        }
        self.history_cursor = None;
    }
    /// Appends a transcript entry only when provenance visibility allows main display.
    pub fn push_entry(&mut self, entry: TranscriptEntry) {
        match entry.visibility {
            MessageVisibility::UserVisible => self.transcript.push(entry),
            MessageVisibility::ActivityOnly => self.activity_line = Some(entry.text),
            MessageVisibility::Internal => {}
        }
    }

    /// Appends a client-local `System` notice that survives `sync_conversation`.
    pub fn push_local_notice(&mut self, entry: TranscriptEntry) {
        let visible_server_count = self
            .transcript
            .iter()
            .filter(|e| e.role != TranscriptRole::System)
            .count()
            .saturating_add(self.cleared_server_entries);
        self.local_notices
            .push((visible_server_count, entry.clone()));
        self.push_entry(entry);
    }

    /// Clears the local viewport while recording how many server entries to hide
    /// across subsequent `sync_conversation` refreshes.
    pub fn clear_local_viewport(&mut self) {
        let server_entries = self
            .transcript
            .iter()
            .filter(|e| e.role != TranscriptRole::System)
            .count();
        self.cleared_server_entries = self.cleared_server_entries.saturating_add(server_entries);
        self.local_notices.clear();
        self.transcript.clear();
    }
}
