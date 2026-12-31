//! Plain-text, chip-span, and ordered submission projections for [`ComposerDraft`].

use super::AttachmentItem;
use super::draft::{ChipKind, ChipSpan, ComposerChip, ComposerDraft, DraftSegment, SubmissionPart};

impl ComposerDraft {
    /// All chips currently present in order with their logical ranges.
    #[must_use]
    pub fn chip_spans(&self) -> Vec<ChipSpan> {
        let mut out = Vec::new();
        let mut pos = 0usize;
        for seg in &self.segments {
            let len = seg.span_len();
            if let DraftSegment::Chip(chip) = seg {
                let (is_attachment, is_failed) = match &chip.kind {
                    ChipKind::PastedText { .. } => (false, false),
                    ChipKind::Attachment(item) => (
                        true,
                        matches!(item.stage, super::AttachmentStage::Failed { .. }),
                    ),
                };
                out.push(ChipSpan {
                    id: chip.id,
                    start: pos,
                    end: pos.saturating_add(len),
                    label: chip.display_label(),
                    is_attachment,
                    is_failed,
                });
            }
            pos = pos.saturating_add(len);
        }
        out
    }

    /// Exact plain UTF-8 text (merging plain text and pasted-text chips; excluding attachments).
    #[must_use]
    pub fn expanded_text(&self) -> String {
        let mut out = String::new();
        for seg in &self.segments {
            match seg {
                DraftSegment::Text(t) => out.push_str(t),
                DraftSegment::Chip(ComposerChip {
                    kind: ChipKind::PastedText { content, .. },
                    ..
                }) => out.push_str(content),
                DraftSegment::Chip(ComposerChip {
                    kind: ChipKind::Attachment(_),
                    ..
                }) => {}
            }
        }
        out
    }

    /// Cursor byte offset inside [`Self::expanded_text`].
    #[must_use]
    pub fn expanded_cursor(&self) -> usize {
        let mut logical = 0usize;
        let mut expanded = 0usize;
        for seg in &self.segments {
            let len = seg.span_len();
            let seg_end = logical.saturating_add(len);
            match seg {
                DraftSegment::Text(t) => {
                    if self.cursor <= seg_end {
                        return expanded.saturating_add(self.cursor.saturating_sub(logical));
                    }
                    expanded = expanded.saturating_add(t.len());
                }
                DraftSegment::Chip(ComposerChip {
                    kind: ChipKind::PastedText { content, .. },
                    ..
                }) => {
                    if self.cursor <= logical {
                        return expanded;
                    }
                    expanded = expanded.saturating_add(content.len());
                    if self.cursor <= seg_end {
                        return expanded;
                    }
                }
                DraftSegment::Chip(ComposerChip {
                    kind: ChipKind::Attachment(_),
                    ..
                }) => {
                    if self.cursor <= seg_end {
                        return expanded;
                    }
                }
            }
            logical = seg_end;
        }
        expanded
    }

    /// Exact ordered sequence of text and attachment parts ready for wire submission.
    #[must_use]
    pub fn to_submission_parts(&self) -> Vec<SubmissionPart> {
        let mut parts = Vec::new();
        let mut text_buf = String::new();
        for seg in &self.segments {
            match seg {
                DraftSegment::Text(t) => text_buf.push_str(t),
                DraftSegment::Chip(ComposerChip {
                    kind: ChipKind::PastedText { content, .. },
                    ..
                }) => text_buf.push_str(content),
                DraftSegment::Chip(ComposerChip {
                    kind: ChipKind::Attachment(item),
                    ..
                }) => {
                    if !text_buf.is_empty() {
                        parts.push(SubmissionPart::Text(std::mem::take(&mut text_buf)));
                    }
                    parts.push(SubmissionPart::Attachment(item.clone()));
                }
            }
        }
        if !text_buf.is_empty() {
            parts.push(SubmissionPart::Text(text_buf));
        }
        parts
    }

    /// References to all attachment chips in order.
    #[must_use]
    pub fn attachments(&self) -> Vec<&AttachmentItem> {
        self.segments
            .iter()
            .filter_map(|seg| match seg {
                DraftSegment::Chip(ComposerChip {
                    kind: ChipKind::Attachment(item),
                    ..
                }) => Some(item),
                _ => None,
            })
            .collect()
    }

    /// Converts `Uploaded` attachment chips to `Persisted` once the host commits the prompt.
    pub fn mark_attachments_persisted(&mut self) {
        for item in self.attachments_mut() {
            if let super::AttachmentStage::Uploaded { blob_id } = &item.stage {
                item.stage = super::AttachmentStage::Persisted {
                    blob_id: blob_id.clone(),
                };
            }
        }
    }

    /// Mutable references to all attachment chips in order.
    pub fn attachments_mut(&mut self) -> Vec<&mut AttachmentItem> {
        self.segments
            .iter_mut()
            .filter_map(|seg| match seg {
                DraftSegment::Chip(ComposerChip {
                    kind: ChipKind::Attachment(item),
                    ..
                }) => Some(item),
                _ => None,
            })
            .collect()
    }
}
