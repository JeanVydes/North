//! Collapsible side inspector rail inspired by `NorteCode`'s `rail.rs`.

mod sections;

use super::hit::{ClickTarget, RowHit, UiHitMap};
use super::paint::{draw_rounded_box, inline_gauge, paint_line};
use crate::repl::precedence::{EffortSpec, resolve_selection};
use crate::repl::state::{ReplState, SessionStatus};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use sections::{format_tokens, paint_modified_files, paint_section_header, paint_tabs_section};
use terminalui::Theme;

/// Renders the compact inspector rail on the right side of wide terminals.
#[allow(
    clippy::too_many_lines,
    reason = "single-pass inspector sections: session, runtime, context, files, and tabs"
)]
pub(super) fn render_rail(
    state: &ReplState,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
    hits: &mut UiHitMap,
) {
    if area.width < 16 || area.height < 8 {
        return;
    }
    let inner = draw_rounded_box(
        buf,
        area,
        Style::default().fg(theme.muted),
        theme.background,
        Some(Line::from(Span::styled(
            " Inspector · Alt+B ",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))),
    );
    let w = inner.width.saturating_sub(2);
    let x = inner.x.saturating_add(1);
    let mut y = inner.y;

    y = paint_section_header(buf, x, y, w, inner.bottom(), "SESSION", theme);
    if y < inner.bottom() {
        let (dot, dot_color, label) = match &state.conversation.status {
            SessionStatus::Connected => ("●", theme.success, "connected"),
            SessionStatus::Connecting => ("◐", theme.warning, "connecting"),
            SessionStatus::Disconnected => ("○", theme.muted, "offline"),
            SessionStatus::Denied(_) => ("✕", theme.destructive, "denied"),
            SessionStatus::Error(_) => ("✕", theme.destructive, "error"),
        };
        paint_line(
            buf,
            x,
            y,
            w,
            &Line::from(vec![
                Span::styled(format!("{dot} "), Style::default().fg(dot_color)),
                Span::styled(label, Style::default().fg(theme.foreground)),
            ]),
        );
        y = y.saturating_add(1);
    }
    if let Some(cid) = state.conversation.conversation_id.as_deref()
        && y < inner.bottom()
    {
        let short = cid.get(..8).unwrap_or(cid);
        paint_line(
            buf,
            x,
            y,
            w,
            &Line::from(Span::styled(
                format!("conv: {short}"),
                Style::default().fg(theme.muted),
            )),
        );
        y = y.saturating_add(1);
    }

    y = y.saturating_add(1);
    y = paint_section_header(buf, x, y, w, inner.bottom(), "RUNTIME", theme);
    let selection = state
        .catalog
        .as_ref()
        .and_then(|cat| resolve_selection(&state.layers, cat).ok());
    if y < inner.bottom() {
        let agent = selection
            .as_ref()
            .map_or("default", |eff| eff.agent.as_str());
        paint_line(
            buf,
            x,
            y,
            w,
            &Line::from(vec![
                Span::styled("agent: ", Style::default().fg(theme.muted)),
                Span::styled(
                    format!("{agent} ↻"),
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
        );
        hits.rows.push(RowHit {
            row: y,
            x_start: x,
            x_end: x.saturating_add(w),
            target: ClickTarget::CycleAgent,
        });
        y = y.saturating_add(1);
    }
    if let Some(eff) = &selection {
        if y < inner.bottom() {
            paint_line(
                buf,
                x,
                y,
                w,
                &Line::from(Span::styled(
                    eff.binding.model.clone(),
                    Style::default().fg(theme.accent),
                )),
            );
            y = y.saturating_add(1);
        }
        if y < inner.bottom() {
            let effort = eff
                .reasoning
                .as_ref()
                .map_or_else(|| "auto".to_owned(), EffortSpec::display);
            paint_line(
                buf,
                x,
                y,
                w,
                &Line::from(Span::styled(
                    format!("{} · {effort}", eff.binding.provider),
                    Style::default().fg(theme.muted),
                )),
            );
            y = y.saturating_add(1);
        }
    }
    if y < inner.bottom() {
        paint_line(
            buf,
            x,
            y,
            w,
            &Line::from(vec![
                Span::styled("mode: ", Style::default().fg(theme.muted)),
                Span::styled(
                    format!("{} ↻", state.config.session.delivery.as_str()),
                    Style::default().fg(theme.accent),
                ),
            ]),
        );
        hits.rows.push(RowHit {
            row: y,
            x_start: x,
            x_end: x.saturating_add(w),
            target: ClickTarget::CycleDeliveryMode,
        });
        y = y.saturating_add(1);
    }

    y = y.saturating_add(1);
    y = paint_section_header(buf, x, y, w, inner.bottom(), "CONTEXT", theme);
    if y < inner.bottom() {
        let gauge = inline_gauge(state.budget.ratio(), usize::from(w.min(14)));
        let pct = state
            .budget
            .percent_used
            .map_or_else(|| "—".to_owned(), |p| format!("{p}%"));
        let gauge_color = if state.budget.ratio() >= 0.85 {
            theme.warning
        } else {
            theme.accent
        };
        paint_line(
            buf,
            x,
            y,
            w,
            &Line::from(vec![
                Span::styled(gauge, Style::default().fg(gauge_color)),
                Span::styled(format!(" {pct}"), Style::default().fg(theme.foreground)),
            ]),
        );
        y = y.saturating_add(1);
    }
    if y < inner.bottom() {
        let limit_label = state
            .budget
            .limit_tokens
            .map_or_else(|| "n/a".to_owned(), format_tokens);
        paint_line(
            buf,
            x,
            y,
            w,
            &Line::from(Span::styled(
                format!(
                    "{} / {limit_label} ({})",
                    format_tokens(state.budget.used_tokens),
                    state.budget.confidence.label()
                ),
                Style::default().fg(theme.muted),
            )),
        );
        y = y.saturating_add(1);
    }
    if state.conversation.compactions_applied > 0 && y < inner.bottom() {
        paint_line(
            buf,
            x,
            y,
            w,
            &Line::from(Span::styled(
                format!("compactions: {}", state.conversation.compactions_applied),
                Style::default().fg(theme.muted),
            )),
        );
        y = y.saturating_add(1);
    }

    y = paint_modified_files(state, buf, x, y, w, inner.bottom(), theme, hits);
    paint_tabs_section(state, buf, x, y, w, inner.bottom(), theme, hits);
}
