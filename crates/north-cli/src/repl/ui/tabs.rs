//! Compact 1-row multi-session tab strip inspired by `NorteCode`'s `session_tabs.rs`.

use super::hit::{ClickTarget, RowHit, UiHitMap};
use super::paint::{fill_rect, paint_line, spinner_frame};
use crate::repl::state::ReplState;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::Theme;
use unicode_width::UnicodeWidthStr;

/// Renders the clickable multi-session tab strip inside `area`.
#[allow(
    clippy::too_many_lines,
    reason = "single-pass tab strip layout, status glyphs, close badges, and click hits"
)]
pub(super) fn render_tabs(
    state: &ReplState,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
    hits: &mut UiHitMap,
) {
    if area.width == 0 || area.height == 0 || state.tabs.is_empty() {
        return;
    }
    fill_rect(buf, area, theme.background);
    let mut x = area.x.saturating_add(1);
    let limit = area.right().saturating_sub(4);
    let can_close = state.tabs.len() > 1;

    for (idx, tab) in state.tabs.iter().enumerate() {
        let active = idx == state.active_tab;
        let streaming = state.tab_is_streaming(idx);
        let (glyph, glyph_color) = if streaming {
            let spin = if state.config.ui.reduced_motion {
                "●"
            } else {
                spinner_frame(state.anim_frame)
            };
            (
                spin,
                if active {
                    theme.background
                } else {
                    theme.accent
                },
            )
        } else if tab.unread && !active {
            ("◆", theme.warning)
        } else {
            (
                "●",
                if active {
                    theme.background
                } else {
                    theme.success
                },
            )
        };

        let title = if active {
            tab.display_title_with(&state.transcript)
        } else {
            tab.display_title()
        };
        let label = format!("{}:{title}", idx.saturating_add(1));
        let close_w = if can_close { 2u16 } else { 0u16 };
        let tab_w = 3u16
            .saturating_add(u16::try_from(label.width()).unwrap_or(12))
            .saturating_add(close_w)
            .saturating_add(1);
        if x.saturating_add(tab_w) > limit {
            break;
        }
        let bg = if active {
            theme.accent
        } else {
            theme.secondary
        };
        let fg = if active {
            theme.background
        } else if tab.unread {
            theme.foreground
        } else {
            theme.muted
        };
        let base = Style::default().fg(fg).bg(bg).add_modifier(if active {
            Modifier::BOLD
        } else {
            Modifier::empty()
        });
        let mut spans = vec![
            Span::styled(" ", base),
            Span::styled(
                glyph,
                Style::default()
                    .fg(glyph_color)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" {label} "), base),
        ];
        if can_close {
            spans.push(Span::styled(
                "× ",
                Style::default()
                    .fg(if active {
                        theme.background
                    } else {
                        theme.muted
                    })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        paint_line(buf, x, area.y, tab_w, &Line::from(spans));
        // Push FocusTab first, then CloseTab so `hit_row().rev()` matches `×` first.
        hits.rows.push(RowHit {
            row: area.y,
            x_start: x,
            x_end: x.saturating_add(tab_w),
            target: ClickTarget::FocusTab(idx),
        });
        if can_close {
            let close_start = x.saturating_add(tab_w).saturating_sub(2);
            hits.rows.push(RowHit {
                row: area.y,
                x_start: close_start,
                x_end: x.saturating_add(tab_w),
                target: ClickTarget::CloseTab(idx),
            });
        }
        x = x.saturating_add(tab_w).saturating_add(1);
    }

    if x.saturating_add(3) <= area.right() {
        let plus_style = Style::default()
            .fg(theme.primary)
            .bg(theme.secondary)
            .add_modifier(Modifier::BOLD);
        paint_line(
            buf,
            x,
            area.y,
            3,
            &Line::from(Span::styled(" + ", plus_style)),
        );
        hits.rows.push(RowHit {
            row: area.y,
            x_start: x,
            x_end: x.saturating_add(3),
            target: ClickTarget::NewTab,
        });
    }
}
