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
        tab.execution.clone_from(&self.execution);
        tab.tools.clone_from(&self.tools);
        tab.tool_order.clone_from(&self.tool_order);
        tab.budget.clone_from(&self.budget);
        tab.composer.clone_from(&self.composer);
        tab.composer_cursor = self.composer_cursor;
        tab.scroll_from_bottom = self.scroll_from_bottom;
        tab.activity_line.clone_from(&self.activity_line);
        tab.last_compaction
            .clone_from(&self.conversation.last_compaction);
        tab.compactions_applied = self.conversation.compactions_applied;
    }

    /// Registers tab `0` synced with the initial hydrated conversation.
    pub fn register_initial_tab(&mut self, conversation_id: String, title: String) {
        if self.tabs.is_empty() {
            let mut tab = ConversationTab::new(conversation_id.clone(), title, None);
            tab.transcript.clone_from(&self.transcript);
            tab.execution.clone_from(&self.execution);
            tab.tools.clone_from(&self.tools);
            tab.tool_order.clone_from(&self.tool_order);
            tab.budget.clone_from(&self.budget);
            tab.composer.clone_from(&self.composer);
            tab.composer_cursor = self.composer_cursor;
            tab.scroll_from_bottom = self.scroll_from_bottom;
            tab.activity_line.clone_from(&self.activity_line);
            tab.last_compaction
                .clone_from(&self.conversation.last_compaction);
            tab.compactions_applied = self.conversation.compactions_applied;
            self.tabs.push(tab);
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
            self.active_tab = idx;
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
        if idx == self.active_tab {
            return;
        }
        let Some(prev) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        if let Some(conv_id) = self.conversation.conversation_id.as_ref() {
            prev.conversation_id.clone_from(conv_id);
        }
        std::mem::swap(&mut prev.transcript, &mut self.transcript);
        std::mem::swap(&mut prev.execution, &mut self.execution);
        std::mem::swap(&mut prev.tools, &mut self.tools);
        std::mem::swap(&mut prev.tool_order, &mut self.tool_order);
        std::mem::swap(&mut prev.budget, &mut self.budget);
        std::mem::swap(&mut prev.composer, &mut self.composer);
        std::mem::swap(&mut prev.composer_cursor, &mut self.composer_cursor);
        std::mem::swap(&mut prev.scroll_from_bottom, &mut self.scroll_from_bottom);
        std::mem::swap(&mut prev.activity_line, &mut self.activity_line);
        std::mem::swap(
            &mut prev.last_compaction,
            &mut self.conversation.last_compaction,
        );
        std::mem::swap(
            &mut prev.compactions_applied,
            &mut self.conversation.compactions_applied,
        );

        let Some(next) = self.tabs.get_mut(idx) else {
            return;
        };
        let next_id = next.conversation_id.clone();
        std::mem::swap(&mut next.transcript, &mut self.transcript);
        std::mem::swap(&mut next.execution, &mut self.execution);
        std::mem::swap(&mut next.tools, &mut self.tools);
        std::mem::swap(&mut next.tool_order, &mut self.tool_order);
        std::mem::swap(&mut next.budget, &mut self.budget);
        std::mem::swap(&mut next.composer, &mut self.composer);
        std::mem::swap(&mut next.composer_cursor, &mut self.composer_cursor);
        std::mem::swap(&mut next.scroll_from_bottom, &mut self.scroll_from_bottom);
        std::mem::swap(&mut next.activity_line, &mut self.activity_line);
        std::mem::swap(
            &mut next.last_compaction,
            &mut self.conversation.last_compaction,
        );
        std::mem::swap(
            &mut next.compactions_applied,
            &mut self.conversation.compactions_applied,
        );
        self.conversation.conversation_id = Some(next_id);
        self.active_tab = idx;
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
        self.sync_active_tab_snapshot();
        let new_idx = self.tabs.len();
        self.tabs
            .push(ConversationTab::new(conversation_id, title, seeded_limit));
        let _ = self.load_tab_into_active(new_idx);
        (new_idx, true)
    }

    /// Closes tab `idx` if more than one tab is open, returning `true` when closed.
    pub fn close_tab(&mut self, idx: usize) -> bool {
        if self.tabs.len() <= 1 || idx >= self.tabs.len() {
            return false;
        }
        self.sync_active_tab_snapshot();
        let _ = self.tabs.remove(idx);
        let next_idx = if idx < self.active_tab {
            self.active_tab.saturating_sub(1)
        } else {
            self.active_tab.min(self.tabs.len().saturating_sub(1))
        };
        let _ = self.load_tab_into_active(next_idx);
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

    fn load_tab_into_active(&mut self, idx: usize) -> bool {
        let Some(tab) = self.tabs.get_mut(idx) else {
            return false;
        };
        tab.unread = false;
        self.active_tab = idx;
        self.conversation.conversation_id = Some(tab.conversation_id.clone());
        self.transcript.clone_from(&tab.transcript);
        self.execution.clone_from(&tab.execution);
        self.tools.clone_from(&tab.tools);
        self.tool_order.clone_from(&tab.tool_order);
        self.budget.clone_from(&tab.budget);
        self.composer.clone_from(&tab.composer);
        self.composer_cursor = tab.composer_cursor;
        self.scroll_from_bottom = tab.scroll_from_bottom;
        self.activity_line.clone_from(&tab.activity_line);
        self.conversation
            .last_compaction
            .clone_from(&tab.last_compaction);
        self.conversation.compactions_applied = tab.compactions_applied;
        self.suggestions.clear();
        self.selected_suggestion = 0;
        self.history_cursor = None;
        true
    }
}
