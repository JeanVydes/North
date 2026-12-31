//! Pure rounded composer box with exact mid-line cursor placement and floating autocomplete.

mod autocomplete;

pub(super) use autocomplete::render_autocomplete;

use super::paint::{draw_rounded_box, paint_line, spinner_frame, wrap_plain};
use crate::repl::precedence::resolve_selection;
use crate::repl::state::{AttachmentStage, ReplState};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::Theme;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Computes the exact composer box height (`3..=8` rows, plus 1 when attachments are staged).
#[must_use]
pub(super) fn composer_height(state: &ReplState, width: u16) -> u16 {
    let text_w = usize::from(width.saturating_sub(6)).max(1);
    let mut lines = 0usize;
    if !state.attachments.is_empty() {
        lines = lines.saturating_add(1);
    }
    if state.composer.is_empty() {
        lines = lines.saturating_add(1);
    } else {
        for raw in state.composer.split('\n') {
            lines = lines.saturating_add(wrap_plain(raw, text_w).len().max(1));
        }
    }
    let h = lines.saturating_add(2).clamp(3, 8);
    u16::try_from(h).unwrap_or(3)
}

/// Renders the rounded composer box inside `area`, returning the terminal
/// cursor coordinate inside the input line when visible.
#[allow(
    clippy::too_many_lines,
    reason = "border title, chips, prompt, cursor-aware wrapped draft"
)]
pub(super) fn render_composer(
    state: &ReplState,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
) -> Option<(u16, u16)> {
    if area.width < 4 || area.height < 3 {
        return None;
    }
    let (border_color, title) = if let Some(exec) = &state.execution {
        let spin = if state.config.ui.reduced_motion {
            "●"
        } else {
            spinner_frame(state.anim_frame)
        };
        let label = format!(
            " {spin} {} · {} · Esc cancel ",
            exec.phase.label(),
            exec.elapsed_label()
        );
        (
            theme.accent,
            Some(Line::from(Span::styled(
                label,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))),
        )
    } else if !state.suggestions.is_empty() {
        let heading = if state.composer.trim_start().starts_with('/') {
            " commands "
        } else {
            " @file mentions "
        };
        (
            theme.primary,
            Some(Line::from(Span::styled(
                heading,
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ))),
        )
    } else {
        let agent = state
            .catalog
            .as_ref()
            .and_then(|cat| resolve_selection(&state.layers, cat).ok())
            .map_or_else(|| "north".to_owned(), |eff| eff.agent);
        let label = format!(" {agent} · Shift+Tab agent · @file ");
        (
            theme.primary,
            Some(Line::from(Span::styled(
                label,
                Style::default().fg(theme.muted),
            ))),
        )
    };

    let inner = draw_rounded_box(
        buf,
        area,
        Style::default().fg(border_color),
        theme.background,
        title,
    );
    let mut row_y = inner.y;
    if !state.attachments.is_empty() && row_y < inner.bottom() {
        let chips = state
            .attachments
            .iter()
            .map(|att| {
                let st = match &att.stage {
                    AttachmentStage::Staged => "staged",
                    AttachmentStage::Uploading { .. } => "uploading",
                    AttachmentStage::Uploaded { .. } => "uploaded",
                    AttachmentStage::Failed { .. } => "failed",
                };
                let name = att
                    .path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file");
                format!("[{name} · {} · {st}]", att.mime)
            })
            .collect::<Vec<_>>()
            .join(" ");
        paint_line(
            buf,
            inner.x.saturating_add(1),
            row_y,
            inner.width.saturating_sub(2),
            &Line::from(Span::styled(chips, Style::default().fg(theme.accent))),
        );
        row_y = row_y.saturating_add(1);
    }

    let prompt_x = inner.x.saturating_add(1);
    let text_x = prompt_x.saturating_add(2);
    let text_w = inner.width.saturating_sub(4);
    let avail_rows = usize::from(inner.bottom().saturating_sub(row_y)).max(1);
    if text_w == 0 {
        return None;
    }
    paint_line(
        buf,
        prompt_x,
        row_y,
        2,
        &Line::from(Span::styled(
            "❯ ",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        )),
    );

    if state.composer.is_empty() {
        paint_line(
            buf,
            text_x,
            row_y,
            text_w,
            &Line::from(Span::styled(
                "Message North, / for commands, or @ for files...",
                Style::default().fg(theme.muted),
            )),
        );
        return Some((text_x, row_y));
    }

    let safe_cursor = clamp_boundary(&state.composer, state.composer_cursor);
    let (wrapped, cur_row, cur_col_byte) =
        wrap_with_cursor(&state.composer, safe_cursor, usize::from(text_w));
    let skip = if cur_row >= avail_rows {
        cur_row.saturating_add(1).saturating_sub(avail_rows)
    } else {
        0
    };
    let mut cursor_pos = None;
    for (idx, line_text) in wrapped.iter().skip(skip).take(avail_rows).enumerate() {
        let abs_row = skip.saturating_add(idx);
        let y = row_y.saturating_add(u16::try_from(idx).unwrap_or(u16::MAX));
        if y >= inner.bottom() {
            break;
        }
        if abs_row == cur_row {
            let split_at = cur_col_byte.min(line_text.len());
            let head = line_text.get(..split_at).unwrap_or("");
            let tail = line_text.get(split_at..).unwrap_or("");
            let cx_off = u16::try_from(head.width())
                .unwrap_or(u16::MAX)
                .min(text_w.saturating_sub(1));
            cursor_pos = Some((text_x.saturating_add(cx_off), y));
            let spans = vec![
                Span::styled(head.to_owned(), Style::default().fg(theme.foreground)),
                Span::styled(
                    "▏",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(tail.to_owned(), Style::default().fg(theme.foreground)),
            ];
            paint_line(buf, text_x, y, text_w, &Line::from(spans));
        } else {
            paint_line(
                buf,
                text_x,
                y,
                text_w,
                &Line::from(Span::styled(
                    line_text.clone(),
                    Style::default().fg(theme.foreground),
                )),
            );
        }
    }
    cursor_pos
}

fn clamp_boundary(text: &str, mut pos: usize) -> usize {
    if pos >= text.len() {
        return text.len();
    }
    while pos > 0 && !text.is_char_boundary(pos) {
        pos = pos.saturating_sub(1);
    }
    pos
}

/// Hard/soft wraps `text` into display lines and returns `(lines, cursor_row, cursor_col_bytes)`.
fn wrap_with_cursor(text: &str, cursor: usize, max_w: usize) -> (Vec<String>, usize, usize) {
    let max_w = max_w.max(1);
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;
    let mut cur_row = 0usize;
    let mut cur_col = 0usize;
    let mut cursor_set = false;

    for (byte_idx, ch) in text.char_indices() {
        if !cursor_set && byte_idx == cursor {
            cur_row = lines.len();
            cur_col = cur.len();
            cursor_set = true;
        }
        if ch == '\n' {
            lines.push(std::mem::take(&mut cur));
            cur_w = 0;
            continue;
        }
        let cw = ch.width().unwrap_or(0);
        if cur_w > 0 && cur_w.saturating_add(cw) > max_w {
            lines.push(std::mem::take(&mut cur));
            cur_w = 0;
        }
        cur.push(ch);
        cur_w = cur_w.saturating_add(cw);
    }
    if !cursor_set {
        cur_row = lines.len();
        cur_col = cur.len();
    }
    lines.push(cur);
    (lines, cur_row, cur_col)
}
