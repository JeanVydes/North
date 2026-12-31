//! Per-tab conversation state and persisted conversation summaries.

use super::{
    ActiveExecutionState, AttachmentItem, CompactionNotice, ComposerDraft, ContextBudgetState,
    ToolCardState, TranscriptEntry, TranscriptRole,
};
use crate::repl::precedence::{EffortSpec, ModelSelector};
use std::collections::BTreeMap;

/// Lightweight persisted conversation entry returned by `north.conversations.list@0.2.0`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationSummary {
    /// Stable conversation identifier.
    pub id: String,
    /// Display name returned by the host.
    pub name: String,
}

/// Self-contained state of one open session tab in the multi-session REPL.
#[derive(Clone, Debug)]
pub struct ConversationTab {
    /// Active conversation ID mounted in this tab.
    pub conversation_id: String,
    /// Server-provided conversation title (e.g., `"repl"` or custom name).
    pub title: String,
    /// Chronological visible transcript entries for this tab.
    pub transcript: Vec<TranscriptEntry>,
    /// In-flight streaming execution state, if running in this tab.
    pub execution: Option<ActiveExecutionState>,
    /// Tool cards correlated to this tab's `CallId`s.
    pub tools: BTreeMap<String, ToolCardState>,
    /// Chronological insertion order of tool `CallId`s.
    pub tool_order: Vec<String>,
    /// Context token budget for this tab.
    pub budget: ContextBudgetState,
    /// Staged multimodal attachments awaiting send for this tab.
    pub attachments: Vec<AttachmentItem>,
    /// Client-local `System` notices `(server_entry_count, entry)` preserved across sync.
    pub local_notices: Vec<(usize, TranscriptEntry)>,
    /// Server entry count hidden locally after `/clear`.
    pub cleared_server_entries: usize,
    /// Per-tab agent override.
    pub agent_override: Option<String>,
    /// Per-tab model override.
    pub model_override: Option<ModelSelector>,
    /// Per-tab reasoning effort override.
    pub effort_override: Option<EffortSpec>,
    /// Independent composer draft (including chips and undo history) preserved per tab.
    pub draft: ComposerDraft,
    /// Independent composer draft text preserved across tab switches.
    pub composer: String,
    /// Independent composer cursor byte offset preserved across tab switches.
    pub composer_cursor: usize,
    /// Scroll offset from bottom for this tab.
    pub scroll_from_bottom: usize,
    /// Compact `ActivityOnly` notice line for this tab.
    pub activity_line: Option<String>,
    /// Latest compaction notice for this tab.
    pub last_compaction: Option<CompactionNotice>,
    /// Total applied compactions reported for this tab.
    pub compactions_applied: u64,
    /// `true` when new output arrived while another tab was focused.
    pub unread: bool,
}

impl ConversationTab {
    /// Constructs a fresh empty tab seeded with an optional context window ceiling.
    #[must_use]
    pub fn new(conversation_id: String, title: String, seeded_limit: Option<u64>) -> Self {
        let mut budget = ContextBudgetState::default();
        if let Some(limit) = seeded_limit {
            budget.seed_limit(limit);
        }
        Self {
            conversation_id,
            title,
            transcript: Vec::new(),
            execution: None,
            tools: BTreeMap::new(),
            tool_order: Vec::new(),
            budget,
            attachments: Vec::new(),
            local_notices: Vec::new(),
            cleared_server_entries: 0,
            agent_override: None,
            model_override: None,
            effort_override: None,
            draft: ComposerDraft::new(),
            composer: String::new(),
            composer_cursor: 0,
            scroll_from_bottom: 0,
            activity_line: None,
            last_compaction: None,
            compactions_applied: 0,
            unread: false,
        }
    }

    /// Compact human-friendly label displayed on the tab strip.
    #[must_use]
    pub fn display_title(&self) -> String {
        self.display_title_with(&self.transcript)
    }

    /// Compact human-friendly label reading the active transcript when focused.
    #[must_use]
    pub fn display_title_with(&self, transcript: &[TranscriptEntry]) -> String {
        if !self.title.is_empty() && !self.title.eq_ignore_ascii_case("repl") {
            return truncate_chars(&self.title, 18);
        }
        if let Some(first_user) = transcript
            .iter()
            .find(|e| e.role == TranscriptRole::User && !e.text.trim().is_empty())
        {
            let first_line = first_user
                .text
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim();
            if !first_line.is_empty() {
                return truncate_chars(first_line, 18);
            }
        }
        truncate_chars(&self.conversation_id, 8)
    }
}

fn truncate_chars(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}
