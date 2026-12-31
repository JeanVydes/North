//! Cursor-aware UTF-8 editing helpers for [`ReplState::composer`].

use super::ReplState;

impl ReplState {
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

    /// Replaces the entire composer draft and places the cursor at the end.
    pub fn composer_set(&mut self, text: String) {
        self.composer_cursor = text.len();
        self.composer = text;
    }

    /// Clears the composer draft and resets the cursor to byte `0`.
    pub fn composer_clear(&mut self) {
        self.composer.clear();
        self.composer_cursor = 0;
    }

    /// Takes the composer draft and resets the cursor to byte `0`.
    pub fn composer_take(&mut self) -> String {
        self.composer_cursor = 0;
        std::mem::take(&mut self.composer)
    }

    /// Inserts one character at the current cursor position.
    pub fn composer_insert_char(&mut self, ch: char) {
        self.clamp_composer_cursor();
        self.composer.insert(self.composer_cursor, ch);
        self.composer_cursor = self.composer_cursor.saturating_add(ch.len_utf8());
    }

    /// Inserts pasted text at the cursor, normalizing CRLF/CR newlines to LF.
    pub fn composer_insert_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.clamp_composer_cursor();
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        self.composer.insert_str(self.composer_cursor, &normalized);
        self.composer_cursor = self.composer_cursor.saturating_add(normalized.len());
    }

    /// Deletes the character immediately before the cursor (`Backspace`).
    pub fn composer_backspace(&mut self) -> bool {
        self.clamp_composer_cursor();
        let Some(prev) = self
            .composer
            .get(..self.composer_cursor)
            .and_then(|head| head.chars().next_back())
        else {
            return false;
        };
        let start = self.composer_cursor.saturating_sub(prev.len_utf8());
        let _ = self.composer.drain(start..self.composer_cursor);
        self.composer_cursor = start;
        true
    }

    /// Deletes the character immediately at/after the cursor (`Delete`).
    pub fn composer_delete_forward(&mut self) -> bool {
        self.clamp_composer_cursor();
        let Some(next) = self
            .composer
            .get(self.composer_cursor..)
            .and_then(|tail| tail.chars().next())
        else {
            return false;
        };
        let end = self.composer_cursor.saturating_add(next.len_utf8());
        let _ = self.composer.drain(self.composer_cursor..end);
        true
    }

    /// Moves the cursor one UTF-8 scalar left.
    pub fn composer_move_left(&mut self) -> bool {
        self.clamp_composer_cursor();
        let Some(prev) = self
            .composer
            .get(..self.composer_cursor)
            .and_then(|head| head.chars().next_back())
        else {
            return false;
        };
        self.composer_cursor = self.composer_cursor.saturating_sub(prev.len_utf8());
        true
    }

    /// Moves the cursor one UTF-8 scalar right.
    pub fn composer_move_right(&mut self) -> bool {
        self.clamp_composer_cursor();
        let Some(next) = self
            .composer
            .get(self.composer_cursor..)
            .and_then(|tail| tail.chars().next())
        else {
            return false;
        };
        self.composer_cursor = self.composer_cursor.saturating_add(next.len_utf8());
        true
    }

    /// Moves the cursor to the start of the current line (`Home`).
    pub fn composer_move_home(&mut self) {
        self.clamp_composer_cursor();
        let start = self
            .composer
            .get(..self.composer_cursor)
            .and_then(|head| head.rfind('\n'))
            .map_or(0, |pos| pos.saturating_add(1));
        self.composer_cursor = start;
    }

    /// Moves the cursor to the end of the current line (`End`).
    pub fn composer_move_end(&mut self) {
        self.clamp_composer_cursor();
        let end = self
            .composer
            .get(self.composer_cursor..)
            .and_then(|tail| tail.find('\n'))
            .map_or(self.composer.len(), |off| {
                self.composer_cursor.saturating_add(off)
            });
        self.composer_cursor = end;
    }

    /// Deletes the previous whitespace-delimited word before the cursor (`Ctrl+W`).
    pub fn composer_delete_prev_word(&mut self) -> bool {
        self.clamp_composer_cursor();
        let Some(head) = self.composer.get(..self.composer_cursor) else {
            return false;
        };
        if head.is_empty() {
            return false;
        }
        let mut end = head.len();
        while let Some(ch) = head.get(..end).and_then(|s| s.chars().next_back()) {
            if !ch.is_whitespace() {
                break;
            }
            end = end.saturating_sub(ch.len_utf8());
        }
        while let Some(ch) = head.get(..end).and_then(|s| s.chars().next_back()) {
            if ch.is_whitespace() {
                break;
            }
            end = end.saturating_sub(ch.len_utf8());
        }
        let _ = self.composer.drain(end..self.composer_cursor);
        self.composer_cursor = end;
        true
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
