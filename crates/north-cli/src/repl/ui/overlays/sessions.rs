//! Interactive persisted-session switcher modal (`Alt+S` / `F12` / `/sessions`).

use super::centered;
use crate::repl::input::filtered_conversations;
use crate::repl::state::ReplState;
use crate::repl::ui::hit::{ClickTarget, RowHit, UiHitMap};
use crate::repl::ui::paint::{draw_rounded_box, paint_line};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::Theme;
use unicode_width::UnicodeWidthStr;

/// Renders the searchable session switcher modal over `area`, returning its bounds.
#[allow(
    clippy::too_many_lines,
    reason = "modal border, filter line, scrollable conversation rows, and click hits"
)]
pub(super) fn render_sessions(
    state: &ReplState,
    query: &str,
    selected: usize,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
    hits: &mut UiHitMap,
) -> Rect {
    let items = filtered_conversations(&state.known_conversations, query);
    let rect = centered(area, 74, 18);
    let inner = draw_rounded_box(
        buf,
        rect,
        Style::default().fg(theme.accent),
        theme.background,
        Some(Line::from(Span::styled(
            format!(
                " Sessions ({}) · Alt+S / F12 · Esc / Tab close ",
                state.known_conversations.len()
            ),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))),
    );
    if inner.height < 2 {
        return rect;
    }
    paint_line(
        buf,
        inner.x.saturating_add(1),
        inner.y,
        inner.width.saturating_sub(2),
        &Line::from(vec![
            Span::styled(
                "> ",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if query.is_empty() {
                    "Filter conversations by id or title..."
                } else {
                    query
                },
                Style::default().fg(if query.is_empty() {
                    theme.muted
                } else {
                    theme.foreground
                }),
            ),
        ]),
    );
    if items.is_empty() {
        paint_line(
            buf,
            inner.x.saturating_add(2),
            inner.y.saturating_add(2),
            inner.width.saturating_sub(4),
            &Line::from(Span::styled(
                "No matching conversations found.",
                Style::default().fg(theme.muted),
            )),
        );
        return rect;
    }

    let sel = selected.min(items.len().saturating_sub(1));
    let rows = usize::from(inner.height.saturating_sub(3)).max(1);
    let start = sel.saturating_add(1).saturating_sub(rows);
    for (idx, conv) in items.iter().skip(start).take(rows).enumerate() {
        let abs = start.saturating_add(idx);
        let active = abs == sel;
        let bg = if active {
            theme.secondary
        } else {
            theme.background
        };
        let y = inner
            .y
            .saturating_add(1)
            .saturating_add(u16::try_from(idx).unwrap_or(u16::MAX));
        let is_current = state.conversation.conversation_id.as_deref() == Some(conv.id.as_str());
        let is_open = state.tabs.iter().any(|t| t.conversation_id == conv.id);
        let badge = if is_current {
            " [active]"
        } else if is_open {
            " [open]"
        } else {
            ""
        };
        let short = conv.id.get(..12).unwrap_or(&conv.id);
        let left_used = 3usize
            .saturating_add(short.width())
            .saturating_add(2)
            .saturating_add(conv.name.width())
            .saturating_add(badge.width());
        let tail = usize::from(inner.width).saturating_sub(left_used);
        paint_line(
            buf,
            inner.x,
            y,
            inner.width,
            &Line::from(vec![
                Span::styled(
                    if active { " ▸ " } else { "   " },
                    Style::default()
                        .fg(theme.primary)
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    short.to_owned(),
                    Style::default()
                        .fg(if active {
                            theme.primary
                        } else {
                            theme.foreground
                        })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("  {}", conv.name),
                    Style::default().fg(theme.muted).bg(bg),
                ),
                Span::styled(
                    badge,
                    Style::default()
                        .fg(if is_current {
                            theme.success
                        } else {
                            theme.accent
                        })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" ".repeat(tail), Style::default().bg(bg)),
            ]),
        );
        hits.rows.push(RowHit {
            row: y,
            x_start: inner.x,
            x_end: inner.right(),
            target: ClickTarget::OpenConversation(conv.id.clone()),
        });
    }
    if inner.height >= 3 {
        let hint_y = inner.bottom().saturating_sub(1);
        paint_line(
            buf,
            inner.x.saturating_add(1),
            hint_y,
            inner.width.saturating_sub(2),
            &Line::from(Span::styled(
                "Enter / click open · ↑↓ / wheel move · Esc / Tab close",
                Style::default().fg(theme.muted),
            )),
        );
    }
    rect
}
