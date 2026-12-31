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

/// Renders the compact 1-row status footer inside `area`, returning the clickable
/// `mode:<policy>` hit rectangle when it fits.
#[allow(
    clippy::too_many_lines,
    reason = "single-pass status, selection, compact gauge, and keybind hint layout"
)]
pub(super) fn render_footer(
    state: &ReplState,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
) -> Option<Rect> {
    if area.width == 0 || area.height == 0 {
        return None;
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
    let mut mode_span_range: Option<(usize, usize)> = None;
    let prefix_w = |spans: &[Span<'_>]| -> usize {
        spans
            .iter()
            .fold(0usize, |acc, s| acc.saturating_add(s.content.width()))
    };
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
            left_spans.push(Span::styled(
                format!(
                    " · {}/{} · effort:{effort} · ",
                    eff.binding.provider, eff.binding.model
                ),
                Style::default().fg(theme.muted).bg(bar_bg),
            ));
            let mode_text = format!("mode:{}", state.config.session.delivery.as_str());
            let start = prefix_w(&left_spans);
            mode_span_range = Some((start, mode_text.width()));
            left_spans.push(Span::styled(
                mode_text,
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
                format!(" · theme:{} · ", state.config.ui.theme),
                Style::default().fg(theme.muted).bg(bar_bg),
            ));
            let mode_text = format!("mode:{}", state.config.session.delivery.as_str());
            let start = prefix_w(&left_spans);
            mode_span_range = Some((start, mode_text.width()));
            left_spans.push(Span::styled(
                mode_text,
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
                format_tokens(state.budget.used_tokens),
                format_tokens(limit),
                state.budget.confidence.label()
            )
        }
        None if state.budget.used_tokens > 0 => format!(
            "ctx {} ({})",
            format_tokens(state.budget.used_tokens),
            state.budget.confidence.label()
        ),
        None => "ctx n/a".to_owned(),
    };
    let hints = KeybindRegistry::default_registry()
        .footer_hints()
        .join(" · ");
    let right_full = if area.width >= 104 {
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
    mode_span_range.and_then(|(start, width)| {
        let sx = u16::try_from(start).ok()?;
        let sw = u16::try_from(width).ok()?;
        if sx < left_max {
            Some(Rect::new(
                area.x.saturating_add(sx),
                area.y,
                sw.min(left_max.saturating_sub(sx)),
                1,
            ))
        } else {
            None
        }
    })
}

fn format_tokens(count: u64) -> String {
    if count >= 1_000_000 {
        let whole = count / 1_000_000;
        let tenth = (count % 1_000_000) / 100_000;
        if tenth == 0 {
            format!("{whole}M")
        } else {
            format!("{whole}.{tenth}M")
        }
    } else if count >= 100_000 {
        format!("{}k", count / 1_000)
    } else {
        count.to_string()
    }
}
