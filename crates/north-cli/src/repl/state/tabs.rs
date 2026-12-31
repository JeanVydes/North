//! Multi-session tab switching, snapshot syncing, and background swap helpers.

use super::{ConversationTab, ReplState};

impl ReplState {
    /// Saves the currently active REPL viewport fields back into `tabs[active_tab]`.
    pub fn sync_active_tab_snapshot(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        if let Some(conv_id) = self.conversation.conversation_id.as_ref() {
            tab.conversation_id.clone_from(conv_id);
        }
        tab.transcript.clone_from(&self.transcript);
        tab.local_notices.clone_from(&self.local_notices);
        tab.cleared_server_entries = self.cleared_server_entries;
        tab.execution.clone_from(&self.execution);
        tab.tools.clone_from(&self.tools);
        tab.tool_order.clone_from(&self.tool_order);
        tab.budget.clone_from(&self.budget);
        tab.attachments.clone_from(&self.attachments);
        tab.agent_override.clone_from(&self.layers.agent_override);
        tab.model_override.clone_from(&self.layers.model_override);
        tab.effort_override.clone_from(&self.layers.effort_override);
        tab.draft.clone_from(&self.draft);
        tab.composer.clone_from(&self.composer);
        tab.composer_cursor = self.composer_cursor;
        tab.scroll_from_bottom = self.scroll_from_bottom;
        tab.activity_line.clone_from(&self.activity_line);
        tab.last_compaction
            .clone_from(&self.conversation.last_compaction);
        tab.compactions_applied = self.conversation.compactions_applied;
    }

    /// Registers tab `0` owning the initial hydrated conversation metadata
    /// while leaving active fields in `self` (no stale ghost copy in `tabs[0]`).
    pub fn register_initial_tab(&mut self, conversation_id: String, title: String) {
        if self.tabs.is_empty() {
            self.tabs
                .push(ConversationTab::new(conversation_id.clone(), title, None));
            self.active_tab = 0;
            self.conversation.conversation_id = Some(conversation_id);
        }
    }

    /// Focuses tab `idx`, preserving the outgoing tab's history, draft, and stream.
    pub fn switch_to_tab(&mut self, idx: usize) -> bool {
        if idx >= self.tabs.len() {
            return false;
        }
        if idx != self.active_tab {
            self.swap_active_with_tab(idx);
        }
        if let Some(tab) = self.tabs.get_mut(idx) {
            tab.unread = false;
        }
        self.suggestions.clear();
        self.selected_suggestion = 0;
        self.history_cursor = None;
        true
    }

    /// Swaps active state fields with `tabs[idx]` without clearing `unread` or drafts.
    ///
    /// Used by background polling to reuse `apply_observe_page` and
    /// `sync_conversation` identically on non-focused tabs.
    pub fn swap_active_with_tab(&mut self, idx: usize) {
        if idx == self.active_tab || idx >= self.tabs.len() || self.active_tab >= self.tabs.len() {
            return;
        }
        let active = self.active_tab;
        self.swap_with_slot(active);
        self.swap_with_slot(idx);
        if let Some(target_id) = self.tabs.get(idx).map(|t| t.conversation_id.clone()) {
            self.conversation.conversation_id = Some(target_id);
        }
        self.active_tab = idx;
    }

    fn swap_with_slot(&mut self, slot: usize) {
        let Some(tab) = self.tabs.get_mut(slot) else {
            return;
        };
        std::mem::swap(&mut tab.transcript, &mut self.transcript);
        std::mem::swap(&mut tab.local_notices, &mut self.local_notices);
        std::mem::swap(
            &mut tab.cleared_server_entries,
            &mut self.cleared_server_entries,
        );
        std::mem::swap(&mut tab.execution, &mut self.execution);
        std::mem::swap(&mut tab.tools, &mut self.tools);
        std::mem::swap(&mut tab.tool_order, &mut self.tool_order);
        std::mem::swap(&mut tab.budget, &mut self.budget);
        std::mem::swap(&mut tab.attachments, &mut self.attachments);
        std::mem::swap(&mut tab.agent_override, &mut self.layers.agent_override);
        std::mem::swap(&mut tab.model_override, &mut self.layers.model_override);
        std::mem::swap(&mut tab.effort_override, &mut self.layers.effort_override);
        std::mem::swap(&mut tab.draft, &mut self.draft);
        std::mem::swap(&mut tab.composer, &mut self.composer);
        std::mem::swap(&mut tab.composer_cursor, &mut self.composer_cursor);
        std::mem::swap(&mut tab.scroll_from_bottom, &mut self.scroll_from_bottom);
        std::mem::swap(&mut tab.activity_line, &mut self.activity_line);
        std::mem::swap(
            &mut tab.last_compaction,
            &mut self.conversation.last_compaction,
        );
        std::mem::swap(
            &mut tab.compactions_applied,
            &mut self.conversation.compactions_applied,
        );
    }

    /// Focuses an existing tab for `conversation_id`, or opens a new tab.
    ///
    /// Returns `(tab_index, created_new_tab)`.
    pub fn open_or_focus_tab(
        &mut self,
        conversation_id: String,
        title: String,
        seeded_limit: Option<u64>,
    ) -> (usize, bool) {
        if let Some(existing) = self
            .tabs
            .iter()
            .position(|t| t.conversation_id == conversation_id)
        {
            let _ = self.switch_to_tab(existing);
            return (existing, false);
        }
        let prev = self.active_tab;
        self.swap_with_slot(prev);
        let new_idx = self.tabs.len();
        self.tabs
            .push(ConversationTab::new(conversation_id, title, seeded_limit));
        self.load_tab_into_active(new_idx);
        (new_idx, true)
    }

    /// Closes tab `idx` if more than one tab is open, returning `true` when closed.
    pub fn close_tab(&mut self, idx: usize) -> bool {
        if self.tabs.len() <= 1 || idx >= self.tabs.len() {
            return false;
        }
        let prev = self.active_tab;
        self.swap_with_slot(prev);
        let _ = self.tabs.remove(idx);
        let next_idx = if idx < prev {
            prev.saturating_sub(1)
        } else {
            prev.min(self.tabs.len().saturating_sub(1))
        };
        self.load_tab_into_active(next_idx);
        true
    }

    /// Returns `true` when the active tab or any background tab is streaming.
    #[must_use]
    pub fn any_tab_streaming(&self) -> bool {
        self.execution.is_some()
            || self
                .tabs
                .iter()
                .enumerate()
                .any(|(i, t)| i != self.active_tab && t.execution.is_some())
    }

    /// Marks tab `idx` unread when `idx` is not currently focused.
    pub fn mark_tab_unread(&mut self, idx: usize) {
        if idx != self.active_tab
            && let Some(tab) = self.tabs.get_mut(idx)
        {
            tab.unread = true;
        }
    }

    /// Returns whether tab `idx` currently has an active execution.
    #[must_use]
    pub fn tab_is_streaming(&self, idx: usize) -> bool {
        if idx == self.active_tab {
            self.execution.is_some()
        } else {
            self.tabs.get(idx).is_some_and(|t| t.execution.is_some())
        }
    }

    fn load_tab_into_active(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.swap_with_slot(idx);
        self.active_tab = idx;
        if let Some(tab) = self.tabs.get_mut(idx) {
            tab.unread = false;
            self.conversation.conversation_id = Some(tab.conversation_id.clone());
        }
        self.suggestions.clear();
        self.selected_suggestion = 0;
        self.history_cursor = None;
    }
}
