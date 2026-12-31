//! Atomic editing, undo/redo, paste, and deletion for [`ComposerDraft`].

use super::AttachmentItem;
use super::draft::{
    ChipKind, ComposerChip, ComposerDraft, DraftSegment, DraftSnapshot, MAX_UNDO_HISTORY,
    TEXT_CHIP_THRESHOLD,
};

impl ComposerDraft {
    pub(super) fn push_undo(&mut self) {
        if self.undo_stack.len() >= MAX_UNDO_HISTORY {
            let _ = self.undo_stack.remove(0);
        }
        self.undo_stack.push(DraftSnapshot {
            segments: self.segments.clone(),
            cursor: self.cursor,
            selection_anchor: self.selection_anchor,
        });
        self.redo_stack.clear();
    }

    fn alloc_chip_id(&mut self) -> u64 {
        let id = self.next_chip_id;
        self.next_chip_id = self.next_chip_id.saturating_add(1);
        id
    }

    /// Undoes the previous mutating edit.
    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        if self.redo_stack.len() >= MAX_UNDO_HISTORY {
            let _ = self.redo_stack.remove(0);
        }
        self.redo_stack.push(DraftSnapshot {
            segments: self.segments.clone(),
            cursor: self.cursor,
            selection_anchor: self.selection_anchor,
        });
        self.segments = prev.segments;
        self.cursor = prev.cursor;
        self.selection_anchor = prev.selection_anchor;
        true
    }

    /// Redoes the most recently undone edit.
    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        if self.undo_stack.len() >= MAX_UNDO_HISTORY {
            let _ = self.undo_stack.remove(0);
        }
        self.undo_stack.push(DraftSnapshot {
            segments: self.segments.clone(),
            cursor: self.cursor,
            selection_anchor: self.selection_anchor,
        });
        self.segments = next.segments;
        self.cursor = next.cursor;
        self.selection_anchor = next.selection_anchor;
        true
    }

    /// Merges adjacent `Text` segments and drops empty `Text` segments.
    fn normalize(&mut self) {
        let mut out: Vec<DraftSegment> = Vec::with_capacity(self.segments.len());
        for seg in self.segments.drain(..) {
            match seg {
                DraftSegment::Text(t) if t.is_empty() => {}
                DraftSegment::Text(t) => {
                    if let Some(DraftSegment::Text(prev)) = out.last_mut() {
                        prev.push_str(&t);
                    } else {
                        out.push(DraftSegment::Text(t));
                    }
                }
                DraftSegment::Chip(chip) => out.push(DraftSegment::Chip(chip)),
            }
        }
        self.segments = out;
        self.cursor = self.snap_cursor(self.cursor, false);
        if let Some(anchor) = self.selection_anchor {
            self.selection_anchor = Some(self.snap_cursor(anchor, false));
        }
    }

    /// Deletes logical range `[start, end)`, atomically expanding across any overlapped chip.
    fn delete_range_raw(&mut self, start: usize, end: usize) {
        let (lo, hi) = self.expand_range_to_chips(start, end);
        if lo >= hi {
            return;
        }
        let mut out = Vec::with_capacity(self.segments.len());
        let mut off = 0usize;
        for seg in self.segments.drain(..) {
            let len = seg.span_len();
            let seg_end = off.saturating_add(len);
            if seg_end <= lo || off >= hi {
                out.push(seg);
            } else if let DraftSegment::Text(text) = seg {
                let keep_head = lo.saturating_sub(off).min(text.len());
                let keep_tail = hi.saturating_sub(off).min(text.len());
                let mut kept = String::new();
                kept.push_str(text.get(..keep_head).unwrap_or(""));
                kept.push_str(text.get(keep_tail..).unwrap_or(""));
                if !kept.is_empty() {
                    out.push(DraftSegment::Text(kept));
                }
            }
            off = seg_end;
        }
        self.segments = out;
        self.cursor = lo;
        self.selection_anchor = None;
        self.normalize();
    }

    /// Inserts `new_seg` at `self.cursor`, replacing any active selection first.
    fn insert_segment_raw(&mut self, new_seg: DraftSegment) {
        if let Some(range) = self.selection_range() {
            self.delete_range_raw(range.start, range.end);
        }
        let pos = self.snap_cursor(self.cursor, false);
        let inserted_len = new_seg.span_len();
        let mut out = Vec::with_capacity(self.segments.len().saturating_add(2));
        let mut off = 0usize;
        let mut placed = false;
        for seg in self.segments.drain(..) {
            let len = seg.span_len();
            let seg_end = off.saturating_add(len);
            if !placed && pos <= off {
                out.push(new_seg.clone());
                placed = true;
            }
            if !placed && pos < seg_end {
                if let DraftSegment::Text(text) = seg {
                    let split = pos.saturating_sub(off).min(text.len());
                    let head = text.get(..split).unwrap_or("").to_owned();
                    let tail = text.get(split..).unwrap_or("").to_owned();
                    if !head.is_empty() {
                        out.push(DraftSegment::Text(head));
                    }
                    out.push(new_seg.clone());
                    if !tail.is_empty() {
                        out.push(DraftSegment::Text(tail));
                    }
                    placed = true;
                } else {
                    out.push(seg);
                }
            } else {
                out.push(seg);
            }
            off = seg_end;
        }
        if !placed {
            out.push(new_seg);
        }
        self.segments = out;
        self.cursor = pos.saturating_add(inserted_len);
        self.selection_anchor = None;
        self.normalize();
    }

    /// Inserts a single character at the cursor.
    pub fn insert_char(&mut self, ch: char) {
        self.push_undo();
        self.insert_segment_raw(DraftSegment::Text(ch.to_string()));
    }

    /// Inserts pasted text: fragments with strictly `> 64` Unicode scalars become visual chips.
    /// Returns `true` when converted into a chip.
    pub fn paste_text(&mut self, raw: &str) -> bool {
        if raw.is_empty() {
            return false;
        }
        let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
        let chars = normalized.chars().count();
        self.push_undo();
        if chars > TEXT_CHIP_THRESHOLD {
            let lines = normalized.lines().count().max(1);
            let id = self.alloc_chip_id();
            self.insert_segment_raw(DraftSegment::Chip(ComposerChip {
                id,
                kind: ChipKind::PastedText {
                    content: normalized,
                    lines,
                    chars,
                },
            }));
            true
        } else {
            self.insert_segment_raw(DraftSegment::Text(normalized));
            false
        }
    }

    /// Inserts an inline attachment chip at the cursor.
    pub fn insert_attachment(&mut self, item: AttachmentItem) {
        self.push_undo();
        let id = self.alloc_chip_id();
        self.insert_segment_raw(DraftSegment::Chip(ComposerChip {
            id,
            kind: ChipKind::Attachment(item),
        }));
    }

    /// Replaces the text in plain-text range `start..end` (used by `@file` completion).
    pub fn replace_plain_range(&mut self, start: usize, end: usize, replacement: &str) {
        let (lo, hi) = if start == end {
            let at = self.snap_cursor(self.expanded_to_logical(start, false), false);
            (at, at)
        } else {
            (
                self.snap_cursor(self.expanded_to_logical(start, true), false),
                self.snap_cursor(self.expanded_to_logical(end, false), true),
            )
        };
        self.push_undo();
        self.delete_range_raw(lo, hi);
        self.cursor = lo;
        if !replacement.is_empty() {
            self.insert_segment_raw(DraftSegment::Text(replacement.to_owned()));
        }
    }

    /// Removes all text/pasted-text segments while preserving inline attachment chips.
    pub fn take_plain_text_keeping_attachments(&mut self) -> String {
        let text = self.expanded_text();
        self.push_undo();
        self.segments.retain(|seg| {
            matches!(
                seg,
                DraftSegment::Chip(ComposerChip {
                    kind: ChipKind::Attachment(_),
                    ..
                })
            )
        });
        self.cursor = self.logical_len();
        self.selection_anchor = None;
        text
    }

    /// Deletes the active selection or the character/chip immediately before the cursor.
    pub fn backspace(&mut self) -> bool {
        if let Some(range) = self.selection_range() {
            self.push_undo();
            self.delete_range_raw(range.start, range.end);
            return true;
        }
        let prev = self.prev_boundary(self.cursor);
        if prev == self.cursor {
            return false;
        }
        self.push_undo();
        self.delete_range_raw(prev, self.cursor);
        true
    }

    /// Deletes the active selection or the character/chip immediately at/after the cursor.
    pub fn delete_forward(&mut self) -> bool {
        if let Some(range) = self.selection_range() {
            self.push_undo();
            self.delete_range_raw(range.start, range.end);
            return true;
        }
        let next = self.next_boundary(self.cursor);
        if next == self.cursor {
            return false;
        }
        self.push_undo();
        self.delete_range_raw(self.cursor, next);
        true
    }

    /// Deletes the previous word or atomically deletes an immediately preceding chip.
    pub fn delete_prev_word(&mut self) -> bool {
        if let Some(range) = self.selection_range() {
            self.push_undo();
            self.delete_range_raw(range.start, range.end);
            return true;
        }
        let pos = self.snap_cursor(self.cursor, false);
        if pos == 0 {
            return false;
        }
        let target = self.prev_word_boundary(pos);
        if target == pos {
            return false;
        }
        self.push_undo();
        self.delete_range_raw(target, pos);
        true
    }
}
