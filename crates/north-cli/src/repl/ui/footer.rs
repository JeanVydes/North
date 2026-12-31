//! Compact 1-row footer pinned flush to the bottom (no 100%-width gauge bar).

use super::paint::{inline_gauge, paint_line};
use crate::repl::keybinds::KeybindRegistry;
use crate::repl::precedence::{EffortSpec, resolve_selection};
use crate::repl::state::{ReplState, SessionStatus};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::Theme;
use unicode_width::UnicodeWidthStr;

/// Renders the compact 1-row status footer inside `area`.
#[allow(
    clippy::too_many_lines,
    reason = "single-pass status, selection, compact gauge, and keybind hint layout"
)]
pub(super) fn render_footer(state: &ReplState, area: Rect, buf: &mut Buffer, theme: &Theme) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let bar_bg = theme.secondary;
    let base_style = Style::default().fg(theme.foreground).bg(bar_bg);
    super::paint::fill_rect(buf, area, bar_bg);

    let (dot, dot_color, status_text) = match &state.conversation.status {
        SessionStatus::Disconnected => ("○", theme.muted, "disconnected"),
        SessionStatus::Connecting => ("◐", theme.warning, "connecting"),
        SessionStatus::Connected => ("●", theme.success, "connected"),
        SessionStatus::Denied(_) => ("✕", theme.destructive, "denied"),
        SessionStatus::Error(_) => ("✕", theme.destructive, "error"),
    };
    let selection = state
        .catalog
        .as_ref()
        .map(|cat| resolve_selection(&state.layers, cat));
    let mut left_spans = vec![
        Span::styled(
            format!(" {dot} "),
            Style::default()
                .fg(dot_color)
                .bg(bar_bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(status_text, base_style),
    ];
    match selection {
        Some(Ok(eff)) => {
            let effort = eff
                .reasoning
                .as_ref()
                .map_or_else(|| "auto".to_owned(), EffortSpec::display);
            left_spans.push(Span::styled(
                " · ",
                Style::default().fg(theme.muted).bg(bar_bg),
            ));
            left_spans.push(Span::styled(
                eff.agent,
                Style::default()
                    .fg(theme.primary)
                    .bg(bar_bg)
                    .add_modifier(Modifier::BOLD),
            ));
            let mode = state.config.session.delivery.as_str();
            left_spans.push(Span::styled(
                format!(
                    " · {}/{} · effort:{effort} · mode:{mode}",
                    eff.binding.provider, eff.binding.model
                ),
                Style::default().fg(theme.muted).bg(bar_bg),
            ));
        }
        Some(Err(_)) => {
            left_spans.push(Span::styled(
                " · selection incomplete",
                Style::default().fg(theme.warning).bg(bar_bg),
            ));
        }
        None => {
            left_spans.push(Span::styled(
                format!(
                    " · theme:{} · mode:{}",
                    state.config.ui.theme,
                    state.config.session.delivery.as_str()
                ),
                Style::default().fg(theme.muted).bg(bar_bg),
            ));
        }
    }

    let ctx_text = match state.budget.limit_tokens {
        Some(limit) => {
            let gauge = inline_gauge(state.budget.ratio(), 8);
            let pct = state.budget.percent_used.unwrap_or(0);
            format!(
                "ctx {}/{} ({}) [{gauge}] {pct}%",
                state.budget.used_tokens,
                limit,
                state.budget.confidence.label()
            )
        }
        None if state.budget.used_tokens > 0 => format!(
            "ctx {} ({})",
            state.budget.used_tokens,
            state.budget.confidence.label()
        ),
        None => "ctx n/a".to_owned(),
    };
    let hints = KeybindRegistry::default_registry()
        .footer_hints()
        .join(" · ");
    let right_full = if area.width >= 96 {
        format!("{ctx_text}  │  {hints} ")
    } else {
        format!("{ctx_text} ")
    };
    let right_w = u16::try_from(right_full.width())
        .unwrap_or(u16::MAX)
        .min(area.width);
    let left_max = area.width.saturating_sub(right_w).saturating_sub(1);

    paint_line(buf, area.x, area.y, left_max, &Line::from(left_spans));
    let rx = area.right().saturating_sub(right_w);
    paint_line(
        buf,
        rx,
        area.y,
        right_w,
        &Line::from(Span::styled(
            right_full,
            Style::default().fg(theme.muted).bg(bar_bg),
        )),
    );
}
