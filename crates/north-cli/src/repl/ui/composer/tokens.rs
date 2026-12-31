//! Visual token layout and wrapping for [`ComposerDraft`] inline pills and selection.

use crate::repl::state::{AttachmentStage, ChipKind, ComposerDraft, DraftSegment};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use terminalui::Theme;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// One visual wrapped line of styled spans produced from a [`ComposerDraft`].
pub(super) struct VisualLine {
    pub(super) spans: Vec<Span<'static>>,
}

/// Renders `draft` into soft/hard-wrapped visual lines with inline chip pills, selection
/// highlights, and an exact caret marker (`▏`).
///
/// Returns `(lines, cursor_row, cursor_col_cells)`.
#[allow(
    clippy::too_many_lines,
    reason = "single-pass text, inline chip pill, selection, and caret layout"
)]
pub(super) fn build_visual_lines(
    draft: &ComposerDraft,
    max_w: usize,
    theme: &Theme,
) -> (Vec<VisualLine>, usize, usize) {
    let max_w = max_w.max(1);
    let sel = draft.selection_range();
    let cursor = draft.cursor();

    let mut lines: Vec<VisualLine> = Vec::new();
    let mut cur_spans: Vec<Span<'static>> = Vec::new();
    let mut cur_w = 0usize;
    let mut cur_row = 0usize;
    let mut cur_col = 0usize;
    let mut cursor_placed = false;
    let mut off = 0usize;

    let place_cursor = |lines_len: usize,
                        col_w: usize,
                        spans: &mut Vec<Span<'static>>,
                        c_row: &mut usize,
                        c_col: &mut usize,
                        placed: &mut bool| {
        if !*placed {
            *c_row = lines_len;
            *c_col = col_w;
            spans.push(Span::styled(
                "▏".to_owned(),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ));
            *placed = true;
        }
    };

    let push_text_run = |text: &str,
                         style: Style,
                         lines: &mut Vec<VisualLine>,
                         cur_spans: &mut Vec<Span<'static>>,
                         cur_w: &mut usize| {
        if text.is_empty() {
            return;
        }
        if let Some(last) = cur_spans.last_mut()
            && last.style == style
        {
            let mut merged = last.content.to_string();
            merged.push_str(text);
            *last = Span::styled(merged, style);
        } else {
            cur_spans.push(Span::styled(text.to_owned(), style));
        }
        *cur_w = cur_w.saturating_add(text.width());
        let _ = lines.len();
    };

    for seg in draft.segments() {
        match seg {
            DraftSegment::Text(text) => {
                for (rel, ch) in text.char_indices() {
                    let abs = off.saturating_add(rel);
                    if abs == cursor {
                        place_cursor(
                            lines.len(),
                            cur_w,
                            &mut cur_spans,
                            &mut cur_row,
                            &mut cur_col,
                            &mut cursor_placed,
                        );
                    }
                    if ch == '\n' {
                        lines.push(VisualLine {
                            spans: std::mem::take(&mut cur_spans),
                        });
                        cur_w = 0;
                        continue;
                    }
                    let cw = ch.width().unwrap_or(0);
                    if cur_w > 0 && cur_w.saturating_add(cw) > max_w {
                        lines.push(VisualLine {
                            spans: std::mem::take(&mut cur_spans),
                        });
                        cur_w = 0;
                    }
                    let selected = sel.as_ref().is_some_and(|r| r.contains(&abs));
                    let style = if selected {
                        Style::default().fg(theme.background).bg(theme.primary)
                    } else {
                        Style::default().fg(theme.foreground)
                    };
                    let mut buf = [0u8; 4];
                    push_text_run(
                        ch.encode_utf8(&mut buf),
                        style,
                        &mut lines,
                        &mut cur_spans,
                        &mut cur_w,
                    );
                }
                off = off.saturating_add(text.len());
            }
            DraftSegment::Chip(chip) => {
                let len = match &chip.kind {
                    ChipKind::PastedText { content, .. } => content.len(),
                    ChipKind::Attachment(_) => 1,
                };
                if off == cursor {
                    place_cursor(
                        lines.len(),
                        cur_w,
                        &mut cur_spans,
                        &mut cur_row,
                        &mut cur_col,
                        &mut cursor_placed,
                    );
                }
                let pill = format!(" {} ", chip.display_label());
                let pill_w = pill.width();
                if cur_w > 0 && cur_w.saturating_add(pill_w) > max_w {
                    lines.push(VisualLine {
                        spans: std::mem::take(&mut cur_spans),
                    });
                    cur_w = 0;
                }
                let chip_end = off.saturating_add(len);
                let selected = sel
                    .as_ref()
                    .is_some_and(|r| r.start < chip_end && r.end > off);
                let base_bg = match &chip.kind {
                    ChipKind::PastedText { .. } => theme.accent,
                    ChipKind::Attachment(item) => {
                        if matches!(item.stage, AttachmentStage::Failed { .. }) {
                            theme.destructive
                        } else {
                            theme.primary
                        }
                    }
                };
                let mut style = Style::default()
                    .fg(theme.background)
                    .bg(base_bg)
                    .add_modifier(Modifier::BOLD);
                if selected {
                    style = style.add_modifier(Modifier::UNDERLINED | Modifier::REVERSED);
                }
                cur_spans.push(Span::styled(pill, style));
                cur_w = cur_w.saturating_add(pill_w);
                off = chip_end;
            }
        }
    }

    if !cursor_placed {
        place_cursor(
            lines.len(),
            cur_w,
            &mut cur_spans,
            &mut cur_row,
            &mut cur_col,
            &mut cursor_placed,
        );
    }
    lines.push(VisualLine { spans: cur_spans });
    (lines, cur_row, cur_col)
}
