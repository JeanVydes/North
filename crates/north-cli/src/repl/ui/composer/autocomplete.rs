//! Floating slash-command autocomplete popup rendered directly above the composer.

use super::super::hit::{ClickTarget, RowHit, UiHitMap};
use super::super::paint::{draw_rounded_box, paint_line};
use crate::repl::state::ReplState;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::Theme;
use unicode_width::UnicodeWidthStr;

/// Renders the floating slash-command autocomplete popup directly above `composer_area`.
#[allow(clippy::too_many_lines, reason = "popup border, rows, hits, and hint")]
pub(in crate::repl::ui) fn render_autocomplete(
    state: &ReplState,
    composer_area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
    hits: &mut UiHitMap,
) {
    if state.suggestions.is_empty() {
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
    hits.autocomplete_rect = Some(rect);
    let sel = state
        .selected_suggestion
        .min(state.suggestions.len().saturating_sub(1));
    let is_mention = state
        .suggestions
        .first()
        .is_some_and(|s| s.value.starts_with('@'));
    let title = format!(
        " {} ({}/{}) ",
        if is_mention {
            "@file mentions"
        } else {
            "slash commands"
        },
        sel.saturating_add(1),
        state.suggestions.len()
    );
    let inner = draw_rounded_box(
        buf,
        rect,
        Style::default().fg(theme.accent),
        theme.background,
        Some(Line::from(Span::styled(
            title,
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))),
    );
    let visible_rows = usize::from(inner.height.saturating_sub(1)).max(1);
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
