//! Atomic cursor snapping, range expansion, selection, and line movement for [`ComposerDraft`].

use super::draft::{ComposerDraft, DraftSegment};

impl ComposerDraft {
    /// Maps a byte offset in [`Self::expanded_text`] to the corresponding logical cursor offset.
    ///
    /// When `is_start` is `true`, advances past zero-width attachment chips sitting at
    /// `expanded_pos` so range edits never swallow adjacent attachments.
    #[must_use]
    pub fn expanded_to_logical(&self, expanded_pos: usize, is_start: bool) -> usize {
        let mut logical = 0usize;
        let mut expanded = 0usize;
        for seg in &self.segments {
            let len = seg.span_len();
            match seg {
                DraftSegment::Text(t) => {
                    let seg_exp_end = expanded.saturating_add(t.len());
                    if expanded_pos < seg_exp_end || (!is_start && expanded_pos == seg_exp_end) {
                        return logical.saturating_add(expanded_pos.saturating_sub(expanded));
                    }
                    expanded = seg_exp_end;
                }
                DraftSegment::Chip(chip) => match &chip.kind {
                    super::draft::ChipKind::PastedText { content, .. } => {
                        let seg_exp_end = expanded.saturating_add(content.len());
                        if expanded_pos < seg_exp_end || (!is_start && expanded_pos == seg_exp_end)
                        {
                            return if expanded_pos <= expanded || is_start {
                                logical
                            } else {
                                logical.saturating_add(len)
                            };
                        }
                        expanded = seg_exp_end;
                    }
                    super::draft::ChipKind::Attachment(_) => {
                        if !is_start && expanded_pos == expanded {
                            return logical;
                        }
                    }
                },
            }
            logical = logical.saturating_add(len);
        }
        logical
    }

    /// Snaps `pos` out of any chip interior and onto a valid UTF-8 boundary.
    #[must_use]
    pub fn snap_cursor(&self, pos: usize, prefer_end: bool) -> usize {
        let total = self.logical_len();
        if pos >= total {
            return total;
        }
        let mut off = 0usize;
        for seg in &self.segments {
            let len = seg.span_len();
            let end = off.saturating_add(len);
            if pos >= off && pos < end {
                match seg {
                    DraftSegment::Chip(_) => {
                        return if pos == off {
                            off
                        } else if prefer_end {
                            end
                        } else {
                            off
                        };
                    }
                    DraftSegment::Text(text) => {
                        let mut rel = pos.saturating_sub(off).min(text.len());
                        while rel > 0 && !text.is_char_boundary(rel) {
                            rel = rel.saturating_sub(1);
                        }
                        return off.saturating_add(rel);
                    }
                }
            }
            off = end;
        }
        total
    }

    /// Expands `[start, end)` so partially overlapped chips are included in full.
    #[must_use]
    pub fn expand_range_to_chips(&self, start: usize, end: usize) -> (usize, usize) {
        let (mut lo, mut hi) = (start.min(end), start.max(end));
        let mut off = 0usize;
        for seg in &self.segments {
            let len = seg.span_len();
            let seg_end = off.saturating_add(len);
            if matches!(seg, DraftSegment::Chip(_)) && lo < seg_end && hi > off {
                lo = lo.min(off);
                hi = hi.max(seg_end);
            }
            off = seg_end;
        }
        (self.snap_cursor(lo, false), self.snap_cursor(hi, true))
    }

    /// Previous atomic cursor boundary (jumps entire chips or one UTF-8 scalar).
    #[must_use]
    pub fn prev_boundary(&self, cursor: usize) -> usize {
        let pos = self.snap_cursor(cursor, false);
        if pos == 0 {
            return 0;
        }
        let mut off = 0usize;
        for seg in &self.segments {
            let len = seg.span_len();
            let seg_end = off.saturating_add(len);
            if pos > off && pos <= seg_end {
                return match seg {
                    DraftSegment::Chip(_) => off,
                    DraftSegment::Text(text) => {
                        let rel = pos.saturating_sub(off).min(text.len());
                        let prev_len = text
                            .get(..rel)
                            .and_then(|h| h.chars().next_back())
                            .map_or(0, char::len_utf8);
                        pos.saturating_sub(prev_len)
                    }
                };
            }
            off = seg_end;
        }
        0
    }

    /// Next atomic cursor boundary (jumps entire chips or one UTF-8 scalar).
    #[must_use]
    pub fn next_boundary(&self, cursor: usize) -> usize {
        let pos = self.snap_cursor(cursor, false);
        let total = self.logical_len();
        if pos >= total {
            return total;
        }
        let mut off = 0usize;
        for seg in &self.segments {
            let len = seg.span_len();
            let seg_end = off.saturating_add(len);
            if pos >= off && pos < seg_end {
                return match seg {
                    DraftSegment::Chip(_) => seg_end,
                    DraftSegment::Text(text) => {
                        let rel = pos.saturating_sub(off).min(text.len());
                        let next_len = text
                            .get(rel..)
                            .and_then(|t| t.chars().next())
                            .map_or(0, char::len_utf8);
                        pos.saturating_add(next_len)
                    }
                };
            }
            off = seg_end;
        }
        total
    }

    pub(super) fn prev_word_boundary(&self, pos: usize) -> usize {
        let mut off = 0usize;
        for seg in &self.segments {
            let len = seg.span_len();
            let seg_end = off.saturating_add(len);
            if pos > off && pos <= seg_end {
                return match seg {
                    DraftSegment::Chip(_) => off,
                    DraftSegment::Text(text) => {
                        let rel = pos.saturating_sub(off).min(text.len());
                        let head = text.get(..rel).unwrap_or("");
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
                        off.saturating_add(end)
                    }
                };
            }
            off = seg_end;
        }
        pos
    }

    /// Moves cursor left atomically (extending selection when `extend_selection` is true).
    pub fn move_left(&mut self, extend_selection: bool) -> bool {
        if extend_selection {
            let anchor = *self.selection_anchor.get_or_insert(self.cursor);
            let prev = self.prev_boundary(self.cursor);
            let moved = prev != self.cursor;
            self.cursor = prev;
            if self.cursor == anchor {
                self.selection_anchor = None;
            }
            return moved;
        }
        if let Some(range) = self.selection_range() {
            self.cursor = range.start;
            self.selection_anchor = None;
            return true;
        }
        self.selection_anchor = None;
        let prev = self.prev_boundary(self.cursor);
        let moved = prev != self.cursor;
        self.cursor = prev;
        moved
    }

    /// Moves cursor right atomically (extending selection when `extend_selection` is true).
    pub fn move_right(&mut self, extend_selection: bool) -> bool {
        if extend_selection {
            let anchor = *self.selection_anchor.get_or_insert(self.cursor);
            let next = self.next_boundary(self.cursor);
            let moved = next != self.cursor;
            self.cursor = next;
            if self.cursor == anchor {
                self.selection_anchor = None;
            }
            return moved;
        }
        if let Some(range) = self.selection_range() {
            self.cursor = range.end;
            self.selection_anchor = None;
            return true;
        }
        self.selection_anchor = None;
        let next = self.next_boundary(self.cursor);
        let moved = next != self.cursor;
        self.cursor = next;
        moved
    }

    /// Moves cursor to the start of the current visual line (jumping whole chips).
    pub fn move_home(&mut self) {
        self.selection_anchor = None;
        let pos = self.snap_cursor(self.cursor, false);
        let mut off = 0usize;
        let mut line_start = 0usize;
        for seg in &self.segments {
            let len = seg.span_len();
            let seg_end = off.saturating_add(len);
            if let DraftSegment::Text(t) = seg {
                let scan_end = pos.min(seg_end).saturating_sub(off).min(t.len());
                if let Some(nl) = t.get(..scan_end).and_then(|h| h.rfind('\n')) {
                    line_start = off.saturating_add(nl).saturating_add(1);
                }
            }
            if seg_end >= pos {
                break;
            }
            off = seg_end;
        }
        self.cursor = line_start;
    }

    /// Moves cursor to the end of the current visual line (jumping whole chips).
    pub fn move_end(&mut self) {
        self.selection_anchor = None;
        let pos = self.snap_cursor(self.cursor, false);
        let mut off = 0usize;
        for seg in &self.segments {
            let len = seg.span_len();
            let seg_end = off.saturating_add(len);
            if let DraftSegment::Text(t) = seg
                && seg_end > pos
            {
                let scan_start = pos.saturating_sub(off).min(t.len());
                if let Some(nl) = t.get(scan_start..).and_then(|tail| tail.find('\n')) {
                    self.cursor = off.saturating_add(scan_start).saturating_add(nl);
                    return;
                }
            }
            off = seg_end;
        }
        self.cursor = self.logical_len();
    }

    /// Selects the entire draft.
    pub fn select_all(&mut self) {
        let total = self.logical_len();
        if total == 0 {
            self.selection_anchor = None;
            self.cursor = 0;
        } else {
            self.selection_anchor = Some(0);
            self.cursor = total;
        }
    }
}
