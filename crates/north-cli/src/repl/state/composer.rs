//! Cursor-aware UTF-8 editing helpers bridging [`ReplState::draft`] and mirrored fields.

use super::{AttachmentItem, ComposerDraft, ReplState};

impl ReplState {
    fn queue_removed_uploaded_blobs(&mut self, prev: &[AttachmentItem]) {
        for item in prev {
            if let super::AttachmentStage::Uploaded { blob_id } = &item.stage {
                let still_present = self.draft.attachments().iter().any(|cur| {
                    matches!(&cur.stage, super::AttachmentStage::Uploaded { blob_id: id } if id == blob_id)
                });
                if !still_present {
                    if !self.pending_blob_releases.iter().any(|id| id == blob_id) {
                        self.pending_blob_releases.push(blob_id.clone());
                    }
                    self.draft.reset_uploaded_blob_in_history(blob_id);
                }
            }
        }
    }

    fn snapshot_attachments(&self) -> Vec<AttachmentItem> {
        self.draft.attachments().into_iter().cloned().collect()
    }

    /// Synchronizes `composer`, `composer_cursor`, and `attachments` from [`Self::draft`].
    pub fn sync_composer_mirror(&mut self) {
        self.composer = self.draft.expanded_text();
        self.composer_cursor = self.draft.expanded_cursor();
        self.attachments = self.draft.attachments().into_iter().cloned().collect();
    }

    /// Clamps `composer_cursor` to a valid UTF-8 boundary inside `composer`.
    pub fn clamp_composer_cursor(&mut self) {
        let len = self.composer.len();
        if self.composer_cursor >= len {
            self.composer_cursor = len;
            return;
        }
        while self.composer_cursor > 0 && !self.composer.is_char_boundary(self.composer_cursor) {
            self.composer_cursor = self.composer_cursor.saturating_sub(1);
        }
    }

    /// Replaces the entire composer draft with plain text and places the cursor at the end.
    pub fn composer_set(&mut self, text: String) {
        let prev = self.snapshot_attachments();
        self.draft.set_plain_text(text);
        self.queue_removed_uploaded_blobs(&prev);
        self.sync_composer_mirror();
    }

    /// Clears the composer draft, selection, and staged inline attachments.
    pub fn composer_clear(&mut self) {
        let prev = self.snapshot_attachments();
        self.draft.clear();
        self.queue_removed_uploaded_blobs(&prev);
        self.sync_composer_mirror();
    }

    /// Takes the plain-text composer draft and clears it.
    pub fn composer_take(&mut self) -> String {
        let taken = self.draft.take();
        self.sync_composer_mirror();
        taken.expanded_text()
    }

    /// Takes plain text (such as a slash command) while keeping inline attachment chips.
    pub fn composer_take_plain_keeping_attachments(&mut self) -> String {
        let text = self.draft.take_plain_text_keeping_attachments();
        self.sync_composer_mirror();
        text
    }

    /// Takes the full [`ComposerDraft`] (preserving exact text + inline attachment order).
    pub fn composer_take_submission(&mut self) -> ComposerDraft {
        let taken = self.draft.take();
        self.sync_composer_mirror();
        taken
    }

    /// Restores a previously taken [`ComposerDraft`] when validation or submit fails.
    pub fn composer_restore_draft(&mut self, draft: ComposerDraft) {
        self.draft = draft;
        self.sync_composer_mirror();
    }

    /// Returns `true` when the composer contains non-empty text or at least one attachment.
    #[must_use]
    pub fn composer_has_submittable_content(&self) -> bool {
        self.draft.has_submittable_content() || !self.attachments.is_empty()
    }

    /// Inserts one character at the current cursor position.
    pub fn composer_insert_char(&mut self, ch: char) {
        self.draft.insert_char(ch);
        self.sync_composer_mirror();
    }

    /// Inserts pasted text verbatim (converting fragments `> 64` chars to visual chips).
    pub fn composer_insert_str(&mut self, text: &str) {
        let _ = self.draft.paste_text(text);
        self.sync_composer_mirror();
    }

    /// Inserts pasted text and reports whether it became a visual text chip.
    pub fn composer_paste_text(&mut self, text: &str) -> bool {
        let chipped = self.draft.paste_text(text);
        self.sync_composer_mirror();
        chipped
    }

    /// Inserts an inline multimodal attachment chip at the current cursor position.
    pub fn composer_insert_attachment(&mut self, item: AttachmentItem) {
        self.draft.insert_attachment(item);
        self.sync_composer_mirror();
    }

    /// Replaces a plain-text byte range inside the composer (used by `@file` completion).
    pub fn composer_replace_range(&mut self, start: usize, end: usize, inserted: &str) {
        let prev = self.snapshot_attachments();
        self.draft.replace_plain_range(start, end, inserted);
        self.queue_removed_uploaded_blobs(&prev);
        self.sync_composer_mirror();
    }

    /// Deletes the active selection, character, or entire chip before the cursor.
    pub fn composer_backspace(&mut self) -> bool {
        let prev = self.snapshot_attachments();
        let changed = self.draft.backspace();
        if changed {
            self.queue_removed_uploaded_blobs(&prev);
            self.sync_composer_mirror();
        }
        changed
    }

    /// Deletes the active selection, character, or entire chip at/after the cursor.
    pub fn composer_delete_forward(&mut self) -> bool {
        let prev = self.snapshot_attachments();
        let changed = self.draft.delete_forward();
        if changed {
            self.queue_removed_uploaded_blobs(&prev);
            self.sync_composer_mirror();
        }
        changed
    }

    /// Moves the cursor one UTF-8 scalar or whole chip left.
    pub fn composer_move_left(&mut self) -> bool {
        let moved = self.draft.move_left(false);
        self.sync_composer_mirror();
        moved
    }

    /// Moves the cursor one UTF-8 scalar or whole chip right.
    pub fn composer_move_right(&mut self) -> bool {
        let moved = self.draft.move_right(false);
        self.sync_composer_mirror();
        moved
    }

    /// Extends the selection one UTF-8 scalar or whole chip left.
    pub fn composer_select_left(&mut self) -> bool {
        let moved = self.draft.move_left(true);
        self.sync_composer_mirror();
        moved
    }

    /// Extends the selection one UTF-8 scalar or whole chip right.
    pub fn composer_select_right(&mut self) -> bool {
        let moved = self.draft.move_right(true);
        self.sync_composer_mirror();
        moved
    }

    /// Selects the entire composer draft.
    pub fn composer_select_all(&mut self) {
        self.draft.select_all();
        self.sync_composer_mirror();
    }

    /// Moves the cursor to the start of the current line (`Home`).
    pub fn composer_move_home(&mut self) {
        self.draft.move_home();
        self.sync_composer_mirror();
    }

    /// Moves the cursor to the end of the current line (`End`).
    pub fn composer_move_end(&mut self) {
        self.draft.move_end();
        self.sync_composer_mirror();
    }

    /// Deletes the previous whitespace-delimited word or whole chip (`Ctrl+W`).
    pub fn composer_delete_prev_word(&mut self) -> bool {
        let prev = self.snapshot_attachments();
        let changed = self.draft.delete_prev_word();
        if changed {
            self.queue_removed_uploaded_blobs(&prev);
            self.sync_composer_mirror();
        }
        changed
    }

    /// Undoes the previous composer edit (`Ctrl+Z`).
    pub fn composer_undo(&mut self) -> bool {
        let changed = self.draft.undo();
        if changed {
            self.sync_composer_mirror();
        }
        changed
    }

    /// Redoes the most recently undone composer edit (`Ctrl+Y` / `Alt+Z`).
    pub fn composer_redo(&mut self) -> bool {
        let changed = self.draft.redo();
        if changed {
            self.sync_composer_mirror();
        }
        changed
    }

    /// Returns the latest non-empty assistant response text for clipboard copy.
    #[must_use]
    pub fn latest_assistant_text(&self) -> Option<&str> {
        self.transcript
            .iter()
            .rev()
            .find(|e| e.role == super::TranscriptRole::Assistant && !e.text.trim().is_empty())
            .map(|e| e.text.as_str())
    }
}
