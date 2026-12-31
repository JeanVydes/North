//! Pure rounded tool card boxes and background shell job strip.

use super::paint::spinner_frame;
use crate::repl::state::{BackgroundJobView, ToolCardState, ToolCardStatus};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::Theme;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Renders one `CallId`-correlated tool call card as a rounded bordered box.
#[must_use]
pub(super) fn render_tool_lines(
    card: &ToolCardState,
    width: u16,
    theme: &Theme,
    anim_frame: usize,
    reduced_motion: bool,
) -> Vec<Line<'static>> {
    let w = usize::from(width);
    if w < 6 {
        return vec![Line::from(Span::styled(
            format!("{} [{}]", card.name, card.status.label()),
            Style::default().fg(theme.muted),
        ))];
    }
    let (icon, accent) = match card.status {
        ToolCardStatus::Started | ToolCardStatus::Running => (
            if reduced_motion {
                "●"
            } else {
                spinner_frame(anim_frame)
            },
            theme.accent,
        ),
        ToolCardStatus::Completed => ("✓", theme.success),
        ToolCardStatus::Failed => ("✗", theme.destructive),
        ToolCardStatus::Cancelled => ("⊘", theme.warning),
        ToolCardStatus::DisclosureDenied => ("⊘", theme.destructive),
        ToolCardStatus::NotExecuted => ("·", theme.muted),
    };
    let border_style = Style::default().fg(theme.muted);
    let duration = card
        .duration_ms
        .map_or_else(String::new, |ms| format!(" · {ms}ms"));
    let arrow = if card.expanded { "▾" } else { "▸" };
    let summary = if card.summary.is_empty() {
        String::new()
    } else {
        format!(" · {}", card.summary)
    };
    let hint = if !card.output.is_empty() && !card.expanded {
        format!(" · {} lines · Ctrl+O", card.output.len())
    } else {
        String::new()
    };
    let title = format!(" {icon} {arrow} {}{summary}{duration}{hint} ", card.name);
    let clipped = clip_cells(&title, w.saturating_sub(4));
    let top_fill = w.saturating_sub(3).saturating_sub(clipped.width());
    let mut lines = vec![Line::from(vec![
        Span::styled("╭─", border_style),
        Span::styled(
            clipped,
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("{}╮", "─".repeat(top_fill)), border_style),
    ])];

    let inner_w = w.saturating_sub(4);
    if card.expanded && !card.output.is_empty() {
        let shown = card.output.iter().rev().take(12).collect::<Vec<_>>();
        for entry in shown.into_iter().rev() {
            let line_text = entry.text.trim_end_matches('\n');
            let body = clip_cells(line_text, inner_w);
            let pad = inner_w.saturating_sub(body.width());
            let fg = if entry.is_stderr {
                theme.warning
            } else {
                theme.foreground
            };
            lines.push(Line::from(vec![
                Span::styled("│ ", border_style),
                Span::styled(body, Style::default().fg(fg)),
                Span::styled(format!("{} │", " ".repeat(pad)), border_style),
            ]));
        }
    }
    lines.push(Line::from(Span::styled(
        format!("╰{}╯", "─".repeat(w.saturating_sub(2))),
        border_style,
    )));
    lines
}

/// Renders compact background shell jobs reported by `north.shell.query`.
#[must_use]
pub(super) fn render_jobs_lines(
    jobs: &[BackgroundJobView],
    width: u16,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for job in jobs.iter().take(4) {
        let mode = if job.is_pty { "pty" } else { "pipe" };
        let text = clip_cells(
            &format!(
                "⚙ bg {} [{mode}/{}] {}",
                job.job_id, job.status, job.command
            ),
            usize::from(width),
        );
        out.push(Line::from(Span::styled(
            text,
            Style::default().fg(theme.muted),
        )));
    }
    out
}

fn clip_cells(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let cw = ch.width().unwrap_or(0);
        if used.saturating_add(cw) > max {
            break;
        }
        out.push(ch);
        used = used.saturating_add(cw);
    }
    out
}
