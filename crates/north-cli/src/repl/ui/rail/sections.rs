//! Modified-files, tabs, and shared formatting helpers split from `ui/rail.rs`.

use crate::repl::state::ReplState;
use crate::repl::ui::hit::{ClickTarget, RowHit, UiHitMap};
use crate::repl::ui::paint::{paint_line, spinner_frame};
use crate::repl::ui::tool::diff_line_counts;
use ratatui::buffer::Buffer;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use std::path::Path;
use terminalui::Theme;

pub(super) fn paint_section_header(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    w: u16,
    bottom: u16,
    title: &str,
    theme: &Theme,
) -> u16 {
    if y >= bottom {
        return y;
    }
    paint_line(
        buf,
        x,
        y,
        w,
        &Line::from(Span::styled(
            title,
            Style::default()
                .fg(theme.muted)
                .add_modifier(Modifier::BOLD),
        )),
    );
    y.saturating_add(1)
}

#[allow(clippy::too_many_arguments, reason = "paint coordinates and hit map")]
pub(super) fn paint_modified_files(
    state: &ReplState,
    buf: &mut Buffer,
    x: u16,
    mut y: u16,
    w: u16,
    bottom: u16,
    theme: &Theme,
    hits: &mut UiHitMap,
) -> u16 {
    let modified: Vec<_> = state
        .tool_order
        .iter()
        .rev()
        .filter_map(|id| state.tools.get(id))
        .filter_map(|card| {
            let (Some(old), Some(new)) = (&card.old_text, &card.new_text) else {
                return None;
            };
            let (add, rem) = diff_line_counts(old, new);
            let label = if card.summary.is_empty() {
                card.name.as_str()
            } else {
                Path::new(&card.summary)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&card.summary)
            };
            Some((card.call_id.clone(), label.to_owned(), add, rem))
        })
        .take(5)
        .collect();
    if modified.is_empty() {
        return y;
    }
    y = y.saturating_add(1);
    y = paint_section_header(buf, x, y, w, bottom, "MODIFIED FILES", theme);
    for (call_id, label, add, rem) in modified {
        if y >= bottom {
            break;
        }
        paint_line(
            buf,
            x,
            y,
            w,
            &Line::from(vec![
                Span::styled(format!("+{add}"), Style::default().fg(theme.success)),
                Span::styled(" ", Style::default()),
                Span::styled(format!("-{rem}"), Style::default().fg(theme.destructive)),
                Span::styled(format!(" {label}"), Style::default().fg(theme.foreground)),
            ]),
        );
        hits.rows.push(RowHit {
            row: y,
            x_start: x,
            x_end: x.saturating_add(w),
            target: ClickTarget::OpenToolDiff(call_id),
        });
        y = y.saturating_add(1);
    }
    y
}

#[allow(clippy::too_many_arguments, reason = "paint coordinates and hit map")]
pub(super) fn paint_tabs_section(
    state: &ReplState,
    buf: &mut Buffer,
    x: u16,
    mut y: u16,
    w: u16,
    bottom: u16,
    theme: &Theme,
    hits: &mut UiHitMap,
) {
    if state.tabs.len() <= 1 {
        return;
    }
    y = y.saturating_add(1);
    y = paint_section_header(buf, x, y, w, bottom, "TABS", theme);
    for (idx, tab) in state.tabs.iter().enumerate() {
        if y >= bottom {
            break;
        }
        let active = idx == state.active_tab;
        let streaming = state.tab_is_streaming(idx);
        let marker = if streaming {
            spinner_frame(state.anim_frame)
        } else if tab.unread && !active {
            "◆"
        } else if active {
            "▸"
        } else {
            "·"
        };
        let color = if streaming {
            theme.accent
        } else if tab.unread && !active {
            theme.warning
        } else if active {
            theme.primary
        } else {
            theme.muted
        };
        let title = if active {
            tab.display_title_with(&state.transcript)
        } else {
            tab.display_title()
        };
        paint_line(
            buf,
            x,
            y,
            w,
            &Line::from(vec![
                Span::styled(format!("{marker} "), Style::default().fg(color)),
                Span::styled(
                    format!("{}:{title}", idx.saturating_add(1)),
                    Style::default().fg(if active {
                        theme.foreground
                    } else {
                        theme.muted
                    }),
                ),
            ]),
        );
        hits.rows.push(RowHit {
            row: y,
            x_start: x,
            x_end: x.saturating_add(w),
            target: ClickTarget::FocusTab(idx),
        });
        y = y.saturating_add(1);
    }
}

pub(super) fn format_tokens(count: u64) -> String {
    if count >= 1_000_000 {
        let whole = count / 1_000_000;
        let tenth = (count % 1_000_000) / 100_000;
        if tenth == 0 {
            format!("{whole}M")
        } else {
            format!("{whole}.{tenth}M")
        }
    } else if count >= 1_000 {
        format!("{}k", count / 1_000)
    } else {
        count.to_string()
    }
}
