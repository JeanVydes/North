//! Pure rounded composer box and floating slash-command autocomplete popup.

use super::hit::{ClickTarget, RowHit, UiHitMap};
use super::paint::{draw_rounded_box, paint_line, spinner_frame, wrap_plain};
use crate::repl::state::{AttachmentStage, ReplState};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::Theme;
use unicode_width::UnicodeWidthStr;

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
#[allow(clippy::too_many_lines, reason = "border, chips, prompt, and draft")]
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
    } else if !state.suggestions.is_empty() && state.composer.trim_start().starts_with('/') {
        (
            theme.primary,
            Some(Line::from(Span::styled(
                " commands ",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ))),
        )
    } else {
        (theme.primary, None)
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
                "Message North or type / for commands...",
                Style::default().fg(theme.muted),
            )),
        );
        return Some((text_x, row_y));
    }
    let mut wrapped = Vec::new();
    for raw in state.composer.split('\n') {
        wrapped.extend(wrap_plain(raw, usize::from(text_w)));
    }
    let skip = wrapped.len().saturating_sub(avail_rows);
    let visible: Vec<&String> = wrapped.iter().skip(skip).collect();
    let mut cursor_pos = None;
    for (idx, text) in visible.iter().enumerate() {
        let y = row_y.saturating_add(u16::try_from(idx).unwrap_or(u16::MAX));
        if y >= inner.bottom() {
            break;
        }
        let mut spans = vec![Span::styled(
            (*text).clone(),
            Style::default().fg(theme.foreground),
        )];
        if idx.saturating_add(1) == visible.len() {
            let cx_off = u16::try_from(text.width())
                .unwrap_or(u16::MAX)
                .min(text_w.saturating_sub(1));
            cursor_pos = Some((text_x.saturating_add(cx_off), y));
            spans.push(Span::styled(
                "▏",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        paint_line(buf, text_x, y, text_w, &Line::from(spans));
    }
    cursor_pos
}

/// Renders the floating slash-command autocomplete popup directly above `composer_area`.
#[allow(clippy::too_many_lines, reason = "popup border, rows, hits, and hint")]
pub(super) fn render_autocomplete(
    state: &ReplState,
    composer_area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
    hits: &mut UiHitMap,
) {
    if state.suggestions.is_empty() || !state.composer.trim_start().starts_with('/') {
        return;
    }
    let count = state.suggestions.len().min(7);
    let max_h = composer_area.y.saturating_sub(1);
    let popup_h = u16::try_from(count.saturating_add(3))
        .unwrap_or(4)
        .min(max_h);
    if popup_h < 4 || composer_area.width < 24 {
        return;
    }
    let popup_w = composer_area.width.min(72);
    let popup_y = composer_area.y.saturating_sub(popup_h);
    let popup_x = composer_area.x;
    let rect = Rect::new(popup_x, popup_y, popup_w, popup_h);
    let inner = draw_rounded_box(
        buf,
        rect,
        Style::default().fg(theme.accent),
        theme.background,
        Some(Line::from(Span::styled(
            " slash commands ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))),
    );
    let visible_rows = usize::from(inner.height.saturating_sub(1)).max(1);
    let sel = state
        .selected_suggestion
        .min(state.suggestions.len().saturating_sub(1));
    let start = sel.saturating_add(1).saturating_sub(visible_rows);
    for (row_idx, item) in state
        .suggestions
        .iter()
        .skip(start)
        .take(visible_rows)
        .enumerate()
    {
        let y = inner
            .y
            .saturating_add(u16::try_from(row_idx).unwrap_or(u16::MAX));
        let abs = start.saturating_add(row_idx);
        let active = abs == sel;
        let row_bg = if active {
            theme.secondary
        } else {
            theme.background
        };
        let prefix = if active { " ▸ " } else { "   " };
        let val_style = Style::default()
            .fg(if active {
                theme.primary
            } else {
                theme.foreground
            })
            .bg(row_bg)
            .add_modifier(if active {
                Modifier::BOLD
            } else {
                Modifier::empty()
            });
        let det_style = Style::default().fg(theme.muted).bg(row_bg);
        let pad_w = 22usize.saturating_sub(item.value.width()).max(2);
        let line_w = inner.width;
        let used = prefix
            .width()
            .saturating_add(item.value.width())
            .saturating_add(pad_w)
            .saturating_add(item.detail.width());
        let tail = usize::from(line_w).saturating_sub(used);
        paint_line(
            buf,
            inner.x,
            y,
            line_w,
            &Line::from(vec![
                Span::styled(prefix, val_style),
                Span::styled(item.value.clone(), val_style),
                Span::styled(" ".repeat(pad_w), det_style),
                Span::styled(item.detail.clone(), det_style),
                Span::styled(" ".repeat(tail), det_style),
            ]),
        );
        hits.rows.push(RowHit {
            row: y,
            x_start: inner.x,
            x_end: inner.right(),
            target: ClickTarget::SelectSuggestion(abs),
        });
    }
    if inner.height >= 2 {
        let hint_y = inner.bottom().saturating_sub(1);
        paint_line(
            buf,
            inner.x.saturating_add(1),
            hint_y,
            inner.width.saturating_sub(2),
            &Line::from(Span::styled(
                "Tab complete · Enter select · ↑↓ move · Esc close",
                Style::default().fg(theme.muted),
            )),
        );
    }
}
