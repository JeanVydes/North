//! Centered rounded modal overlays (`Palette`, `Help`, `Diff`, `Notice`) and wrapped `Toast`.

mod modals;
mod sessions;

use super::hit::{ClickTarget, RowHit, UiHitMap};
use super::paint::{draw_rounded_box, paint_line, wrap_plain};
use crate::repl::input::filtered_palette;
use crate::repl::state::{ActiveOverlay, ReplState};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::Theme;
use unicode_width::UnicodeWidthStr;

/// Renders the active modal overlay centered over `area`, returning its bounds.
pub(super) fn render_overlay(
    state: &ReplState,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
    hits: &mut UiHitMap,
) -> Option<Rect> {
    match &state.overlay {
        ActiveOverlay::None => None,
        ActiveOverlay::Palette { query, selected } => {
            Some(render_palette(query, *selected, area, buf, theme, hits))
        }
        ActiveOverlay::Sessions { query, selected } => Some(sessions::render_sessions(
            state, query, *selected, area, buf, theme, hits,
        )),
        ActiveOverlay::Help => Some(modals::render_help(area, buf, theme)),
        ActiveOverlay::Diff {
            title,
            old_text,
            new_text,
            split,
        } => Some(modals::render_diff(
            title, old_text, new_text, *split, area, buf, theme,
        )),
        ActiveOverlay::Notice { title, message } => {
            Some(modals::render_notice(title, message, area, buf, theme))
        }
    }
}

/// Renders a bottom-right wrapped rounded toast notification pill inside `main_area`,
/// directly above `composer_area` so it never hides the Inspector rail or welcome hero.
pub(super) fn render_toast(
    state: &ReplState,
    main_area: Rect,
    composer_area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
) {
    let Some(msg) = state.toast.as_deref() else {
        return;
    };
    if main_area.width < 18 || main_area.height < 5 {
        return;
    }
    let max_w = main_area.width.saturating_sub(4).min(56);
    let inner_w = usize::from(max_w.saturating_sub(4)).max(1);
    let lines: Vec<String> = wrap_plain(msg, inner_w).into_iter().take(3).collect();
    let h = u16::try_from(lines.len().saturating_add(2))
        .unwrap_or(3)
        .min(5);
    let x = main_area.right().saturating_sub(max_w).saturating_sub(1);
    let y = composer_area
        .y
        .saturating_sub(h)
        .max(main_area.y.saturating_add(1));
    let rect = Rect::new(x, y, max_w, h);
    let is_err = msg.contains("failed") || msg.contains("error") || msg.contains("denied");
    let color = if is_err {
        theme.destructive
    } else {
        theme.accent
    };
    let inner = draw_rounded_box(
        buf,
        rect,
        Style::default().fg(color),
        theme.secondary,
        Some(Line::from(Span::styled(
            if is_err { " Error " } else { " Notice " },
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ))),
    );
    for (idx, text) in lines.iter().enumerate() {
        paint_line(
            buf,
            inner.x.saturating_add(1),
            inner
                .y
                .saturating_add(u16::try_from(idx).unwrap_or(u16::MAX)),
            inner.width.saturating_sub(2),
            &Line::from(Span::styled(
                text.clone(),
                Style::default().fg(theme.foreground).bg(theme.secondary),
            )),
        );
    }
}

pub(super) fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let width = w.min(area.width.saturating_sub(2)).max(10.min(area.width));
    let height = h.min(area.height.saturating_sub(2)).max(5.min(area.height));
    let x = area.x.saturating_add(area.width.saturating_sub(width) / 2);
    let y = area
        .y
        .saturating_add(area.height.saturating_sub(height) / 2);
    Rect::new(x, y, width, height)
}

#[allow(
    clippy::too_many_lines,
    reason = "palette modal, scroll window, and row hits"
)]
fn render_palette(
    query: &str,
    selected: usize,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
    hits: &mut UiHitMap,
) -> Rect {
    let items = filtered_palette(query);
    let rect = centered(area, 72, 16);
    let inner = draw_rounded_box(
        buf,
        rect,
        Style::default().fg(theme.primary),
        theme.background,
        Some(Line::from(Span::styled(
            " Command Palette · Ctrl+K / F2 ",
            Style::default()
                .fg(theme.primary)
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
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if query.is_empty() {
                    "Type to filter commands..."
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
    let sel = selected.min(items.len().saturating_sub(1));
    let rows = usize::from(inner.height.saturating_sub(2)).max(1);
    let start = sel.saturating_add(1).saturating_sub(rows);
    for (idx, item) in items.iter().skip(start).take(rows).enumerate() {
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
        let pad = 16usize.saturating_sub(item.name.width()).max(2);
        let tail = usize::from(inner.width)
            .saturating_sub(3)
            .saturating_sub(item.name.width())
            .saturating_sub(pad)
            .saturating_sub(item.summary.width());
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
                    item.name,
                    Style::default()
                        .fg(if active {
                            theme.primary
                        } else {
                            theme.foreground
                        })
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" ".repeat(pad), Style::default().bg(bg)),
                Span::styled(item.summary, Style::default().fg(theme.muted).bg(bg)),
                Span::styled(" ".repeat(tail), Style::default().bg(bg)),
            ]),
        );
        hits.rows.push(RowHit {
            row: y,
            x_start: inner.x,
            x_end: inner.right(),
            target: ClickTarget::SelectPaletteItem(abs),
        });
    }
    rect
}
