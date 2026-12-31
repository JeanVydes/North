//! Help, diff, and notice modal renderers split out from `overlays.rs`.

use super::centered;
use crate::repl::keybinds::KeybindRegistry;
use crate::repl::ui::paint::{draw_rounded_box, paint_line, wrap_plain};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::Theme;

pub(super) fn render_help(area: Rect, buf: &mut Buffer, theme: &Theme) {
    let rect = centered(area, 76, 24);
    let inner = draw_rounded_box(
        buf,
        rect,
        Style::default().fg(theme.accent),
        theme.background,
        Some(Line::from(Span::styled(
            " North REPL Help · Esc to close ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))),
    );
    let mut y = inner.y;
    paint_line(
        buf,
        inner.x.saturating_add(1),
        y,
        inner.width.saturating_sub(2),
        &Line::from(Span::styled(
            "Commands",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        )),
    );
    y = y.saturating_add(1);
    for item in crate::repl::command::command_items() {
        if y >= inner.bottom().saturating_sub(1) {
            break;
        }
        paint_line(
            buf,
            inner.x.saturating_add(1),
            y,
            inner.width.saturating_sub(2),
            &Line::from(vec![
                Span::styled(
                    format!("{:<22}", item.name),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(item.summary, Style::default().fg(theme.foreground)),
            ]),
        );
        y = y.saturating_add(1);
    }
    y = y.saturating_add(1);
    if y < inner.bottom() {
        paint_line(
            buf,
            inner.x.saturating_add(1),
            y,
            inner.width.saturating_sub(2),
            &Line::from(Span::styled(
                "Keybindings",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            )),
        );
        y = y.saturating_add(1);
    }
    for binding in KeybindRegistry::default_registry().help_entries() {
        if y >= inner.bottom() {
            break;
        }
        paint_line(
            buf,
            inner.x.saturating_add(1),
            y,
            inner.width.saturating_sub(2),
            &Line::from(vec![
                Span::styled(
                    format!("{:<14}", binding.chord.to_string()),
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(binding.description, Style::default().fg(theme.muted)),
            ]),
        );
        y = y.saturating_add(1);
    }
}

pub(super) fn render_diff(
    title: &str,
    old_text: &str,
    new_text: &str,
    split: bool,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
) {
    let mode = if split { "split" } else { "unified" };
    let rect = centered(
        area,
        area.width.saturating_sub(6),
        area.height.saturating_sub(4),
    );
    let inner = draw_rounded_box(
        buf,
        rect,
        Style::default().fg(theme.accent),
        theme.background,
        Some(Line::from(Span::styled(
            format!(" Diff: {title} ({mode}) · s toggle · Esc close "),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))),
    );
    let mut y = inner.y;
    for line in old_text.lines() {
        if y >= inner.bottom() {
            break;
        }
        paint_line(
            buf,
            inner.x.saturating_add(1),
            y,
            inner.width.saturating_sub(2),
            &Line::from(Span::styled(
                format!("- {line}"),
                Style::default().fg(theme.destructive),
            )),
        );
        y = y.saturating_add(1);
    }
    for line in new_text.lines() {
        if y >= inner.bottom() {
            break;
        }
        paint_line(
            buf,
            inner.x.saturating_add(1),
            y,
            inner.width.saturating_sub(2),
            &Line::from(Span::styled(
                format!("+ {line}"),
                Style::default().fg(theme.success),
            )),
        );
        y = y.saturating_add(1);
    }
}

pub(super) fn render_notice(
    title: &str,
    message: &str,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
) {
    let rect = centered(area, 64, 10);
    let inner = draw_rounded_box(
        buf,
        rect,
        Style::default().fg(theme.warning),
        theme.background,
        Some(Line::from(Span::styled(
            format!(" {title} · Esc close "),
            Style::default()
                .fg(theme.warning)
                .add_modifier(Modifier::BOLD),
        ))),
    );
    for (idx, line) in wrap_plain(message, usize::from(inner.width.saturating_sub(2)).max(1))
        .into_iter()
        .take(usize::from(inner.height))
        .enumerate()
    {
        paint_line(
            buf,
            inner.x.saturating_add(1),
            inner
                .y
                .saturating_add(u16::try_from(idx).unwrap_or(u16::MAX)),
            inner.width.saturating_sub(2),
            &Line::from(Span::styled(line, Style::default().fg(theme.foreground))),
        );
    }
}
