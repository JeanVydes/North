//! Visual-only composer draft model with atomic pasted-text and attachment chips.
//!
//! Domain contracts and model payloads never see chip metadata: [`ComposerDraft::expanded_text`]
//! and [`ComposerDraft::to_submission_parts`] emit pure plain UTF-8 text and ordered attachments.

use super::AttachmentItem;
use std::ops::Range;

/// Pasted fragments strictly longer than this many Unicode scalars become visual chips.
pub const TEXT_CHIP_THRESHOLD: usize = 64;
/// Maximum retained undo/redo snapshots per tab.
pub const MAX_UNDO_HISTORY: usize = 64;

/// Payload backing one visual composer chip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChipKind {
    /// Long pasted text stored verbatim (including multiline newlines).
    PastedText {
        /// Exact original pasted UTF-8 content (CRLF/CR normalized to LF).
        content: String,
        /// Number of lines in `content`.
        lines: usize,
        /// Number of Unicode scalar values in `content`.
        chars: usize,
    },
    /// Attached image, PDF, audio, video, or UTF-8 document.
    Attachment(AttachmentItem),
}

/// One atomic visual chip inside a [`ComposerDraft`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComposerChip {
    /// Stable monotonic chip ID within this draft.
    pub id: u64,
    /// Chip payload.
    pub kind: ChipKind,
}

impl ComposerChip {
    /// Logical cursor span length (`content.len()` for text chips, `1` slot for attachments).
    #[must_use]
    pub(super) fn span_len(&self) -> usize {
        match &self.kind {
            ChipKind::PastedText { content, .. } => content.len(),
            ChipKind::Attachment(_) => 1,
        }
    }

    /// Compact inline pill label rendered in the composer UI.
    #[must_use]
    pub fn display_label(&self) -> String {
        match &self.kind {
            ChipKind::PastedText { lines, chars, .. } => {
                if *lines > 1 {
                    format!("paste {lines}L · {chars}ch")
                } else {
                    format!("paste {chars}ch")
                }
            }
            ChipKind::Attachment(item) => {
                format!(
                    "{} · {} · {}",
                    item.display_name(),
                    item.mime,
                    item.stage_label()
                )
            }
        }
    }
}

/// One ordered piece of a composer draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DraftSegment {
    /// Plain editable UTF-8 text.
    Text(String),
    /// Atomic visual chip (pasted text or attachment).
    Chip(ComposerChip),
}

impl DraftSegment {
    #[must_use]
    pub(super) fn span_len(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Chip(chip) => chip.span_len(),
        }
    }
}

/// Projection of one chip's logical range in the draft coordinate space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChipSpan {
    /// Chip identifier.
    pub id: u64,
    /// Logical byte/slot start offset.
    pub start: usize,
    /// Logical byte/slot end offset (exclusive).
    pub end: usize,
    /// Rendered pill label.
    pub label: String,
    /// Whether this chip represents an attachment (`true`) or pasted text (`false`).
    pub is_attachment: bool,
    /// Whether this chip is in a failed upload state.
    pub is_failed: bool,
}

/// Ordered domain-neutral part produced when submitting a draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubmissionPart {
    /// Verbatim plain UTF-8 text (consecutive text + pasted-text chips merged).
    Text(String),
    /// Multimodal attachment placed at its exact inline position.
    Attachment(AttachmentItem),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DraftSnapshot {
    pub(super) segments: Vec<DraftSegment>,
    pub(super) cursor: usize,
    pub(super) selection_anchor: Option<usize>,
}

/// Representation-independent composer draft with atomic chips, selection, and undo/redo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComposerDraft {
    pub(super) segments: Vec<DraftSegment>,
    pub(super) cursor: usize,
    pub(super) selection_anchor: Option<usize>,
    pub(super) next_chip_id: u64,
    pub(super) undo_stack: Vec<DraftSnapshot>,
    pub(super) redo_stack: Vec<DraftSnapshot>,
}

impl ComposerDraft {
    /// Constructs an empty draft.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Logical total length of all segments.
    #[must_use]
    pub fn logical_len(&self) -> usize {
        self.segments
            .iter()
            .fold(0usize, |acc, s| acc.saturating_add(s.span_len()))
    }

    /// Current logical cursor offset.
    #[must_use]
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Active selection range `(start..end)` ordered ascending, if any.
    #[must_use]
    pub fn selection_range(&self) -> Option<Range<usize>> {
        let anchor = self.selection_anchor?;
        (anchor != self.cursor).then_some(anchor.min(self.cursor)..anchor.max(self.cursor))
    }

    /// Ordered segments for pure visual rendering.
    #[must_use]
    pub fn segments(&self) -> &[DraftSegment] {
        &self.segments
    }

    /// Returns `true` when the draft has neither text nor attachments.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// Returns `true` when the draft has non-whitespace text or at least one attachment.
    #[must_use]
    pub fn has_submittable_content(&self) -> bool {
        self.segments.iter().any(|seg| match seg {
            DraftSegment::Text(t) => !t.trim().is_empty(),
            DraftSegment::Chip(chip) => match &chip.kind {
                ChipKind::PastedText { content, .. } => !content.trim().is_empty(),
                ChipKind::Attachment(_) => true,
            },
        })
    }

    /// Replaces the draft with plain text.
    pub fn set_plain_text(&mut self, text: String) {
        self.cursor = text.len();
        self.selection_anchor = None;
        self.segments = if text.is_empty() {
            Vec::new()
        } else {
            vec![DraftSegment::Text(text)]
        };
    }

    /// Clears the entire draft and resets cursor and selection.
    pub fn clear(&mut self) {
        self.segments.clear();
        self.cursor = 0;
        self.selection_anchor = None;
    }

    /// Resets any `Uploaded` chip matching `blob_id` inside undo/redo history back to `Staged`
    /// so undoing deletion of a released temporary blob re-uploads cleanly on next submit.
    pub fn reset_uploaded_blob_in_history(&mut self, blob_id: &str) {
        let reset = |stack: &mut Vec<DraftSnapshot>| {
            for snap in stack.iter_mut() {
                for seg in &mut snap.segments {
                    if let DraftSegment::Chip(ComposerChip {
                        kind: ChipKind::Attachment(item),
                        ..
                    }) = seg
                        && matches!(&item.stage, super::AttachmentStage::Uploaded { blob_id: id } if id == blob_id)
                    {
                        item.stage = super::AttachmentStage::Staged;
                    }
                }
            }
        };
        reset(&mut self.undo_stack);
        reset(&mut self.redo_stack);
    }

    /// Takes the draft contents, leaving an empty draft behind.
    #[must_use]
    pub fn take(&mut self) -> Self {
        let taken = self.clone();
        self.clear();
        self.undo_stack.clear();
        self.redo_stack.clear();
        taken
    }
}
