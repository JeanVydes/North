//! Pure rounded tool card boxes (with inline diff preview) and background shell job strip.

use super::paint::spinner_frame;
use crate::repl::state::{JobLifecycle, JobStatus, JobSummary, ToolCardState, ToolCardStatus};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::Theme;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Rendered tool card lines plus optional `[diff ^D]` column range on row 0.
pub(super) struct RenderedToolCard {
    pub(super) lines: Vec<Line<'static>>,
    /// Relative `(x_start, x_end)` cell range of the clickable `[diff ^D]` badge on row 0.
    pub(super) diff_badge_cols: Option<(u16, u16)>,
}

const DIFF_BADGE: &str = "[diff ^D]";

/// Computes `(added, removed)` line counts between `old_text` and `new_text`.
#[must_use]
pub(super) fn diff_line_counts(old_text: &str, new_text: &str) -> (usize, usize) {
    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();
    let common_prefix = old_lines
        .iter()
        .zip(new_lines.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let old_tail = old_lines.get(common_prefix..).unwrap_or(&[]);
    let new_tail = new_lines.get(common_prefix..).unwrap_or(&[]);
    let common_suffix = old_tail
        .iter()
        .rev()
        .zip(new_tail.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let removed = old_tail.len().saturating_sub(common_suffix);
    let added = new_tail.len().saturating_sub(common_suffix);
    (added, removed)
}

/// Renders one `CallId`-correlated tool call card as a rounded bordered box.
#[allow(
    clippy::too_many_lines,
    reason = "single-pass header, diff badge range, inline diff preview, and output lines"
)]
#[must_use]
pub(super) fn render_tool_card(
    card: &ToolCardState,
    width: u16,
    theme: &Theme,
    anim_frame: usize,
    reduced_motion: bool,
) -> RenderedToolCard {
    let w = usize::from(width);
    if w < 6 {
        return RenderedToolCard {
            lines: vec![Line::from(Span::styled(
                format!("{} [{}]", card.name, card.status.label()),
                Style::default().fg(theme.muted),
            ))],
            diff_badge_cols: None,
        };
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
    let has_diff = card.old_text.is_some() && card.new_text.is_some();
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
    let hint = if (!card.output.is_empty() || has_diff) && !card.expanded {
        if has_diff {
            " · ^E/click".to_owned()
        } else {
            format!(" · {} lines · ^E/click", card.output.len())
        }
    } else {
        String::new()
    };
    let diff_stats = match (&card.old_text, &card.new_text) {
        (Some(old), Some(new)) => {
            let (add, rem) = diff_line_counts(old, new);
            format!(" +{add} -{rem}")
        }
        _ => String::new(),
    };
    let title = format!(
        " {icon} {arrow} {}{summary}{diff_stats}{duration}{hint} ",
        card.name
    );
    let badge_reserve = if has_diff && w > 22 {
        DIFF_BADGE.width().saturating_add(3)
    } else {
        0
    };
    let clipped = clip_cells(&title, w.saturating_sub(4).saturating_sub(badge_reserve));
    let mut header_spans = vec![
        Span::styled("╭─", border_style),
        Span::styled(
            clipped.clone(),
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        ),
    ];
    let diff_badge_cols = if badge_reserve > 0 {
        let used = 2usize.saturating_add(clipped.width());
        let fill = w
            .saturating_sub(1)
            .saturating_sub(used)
            .saturating_sub(DIFF_BADGE.width())
            .saturating_sub(2);
        let badge_start = used.saturating_add(fill);
        let badge_end = badge_start
            .saturating_add(DIFF_BADGE.width())
            .saturating_add(2);
        header_spans.push(Span::styled("─".repeat(fill), border_style));
        header_spans.push(Span::styled(
            format!(" {DIFF_BADGE} "),
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ));
        header_spans.push(Span::styled("╮", border_style));
        Some((
            u16::try_from(badge_start).unwrap_or(u16::MAX),
            u16::try_from(badge_end).unwrap_or(u16::MAX),
        ))
    } else {
        let top_fill = w.saturating_sub(3).saturating_sub(clipped.width());
        header_spans.push(Span::styled(
            format!("{}╮", "─".repeat(top_fill)),
            border_style,
        ));
        None
    };
    let mut lines = vec![Line::from(header_spans)];

    let inner_w = w.saturating_sub(4);
    if card.expanded {
        if let (Some(old_text), Some(new_text)) = (&card.old_text, &card.new_text) {
            let old_lines: Vec<&str> = old_text.lines().collect();
            let new_lines: Vec<&str> = new_text.lines().collect();
            for line in old_lines.iter().take(6) {
                push_body_line(
                    &mut lines,
                    &format!("- {line}"),
                    inner_w,
                    border_style,
                    Style::default().fg(theme.destructive),
                );
            }
            for line in new_lines.iter().take(6) {
                push_body_line(
                    &mut lines,
                    &format!("+ {line}"),
                    inner_w,
                    border_style,
                    Style::default().fg(theme.success),
                );
            }
            if old_lines.len() > 6 || new_lines.len() > 6 {
                push_body_line(
                    &mut lines,
                    "… press ^D or click [diff ^D] for full view",
                    inner_w,
                    border_style,
                    Style::default()
                        .fg(theme.muted)
                        .add_modifier(Modifier::ITALIC),
                );
            }
        }
        if !card.output.is_empty() {
            let shown = card.output.iter().rev().take(12).collect::<Vec<_>>();
            for entry in shown.into_iter().rev() {
                let fg = if card.status == ToolCardStatus::Failed {
                    theme.destructive
                } else if entry.is_stderr {
                    theme.warning
                } else {
                    theme.foreground
                };
                push_body_line(
                    &mut lines,
                    entry.text.trim_end_matches('\n'),
                    inner_w,
                    border_style,
                    Style::default().fg(fg),
                );
            }
        }
    }
    lines.push(Line::from(Span::styled(
        format!("╰{}╯", "─".repeat(w.saturating_sub(2))),
        border_style,
    )));
    RenderedToolCard {
        lines,
        diff_badge_cols,
    }
}

fn push_body_line(
    out: &mut Vec<Line<'static>>,
    text: &str,
    inner_w: usize,
    border_style: Style,
    text_style: Style,
) {
    let body = clip_cells(text, inner_w);
    let pad = inner_w.saturating_sub(body.width());
    out.push(Line::from(vec![
        Span::styled("│ ", border_style),
        Span::styled(body, text_style),
        Span::styled(format!("{} │", " ".repeat(pad)), border_style),
    ]));
}

/// Renders compact active jobs reported by `north.jobs.query@0.1.0`.
#[must_use]
pub(super) fn render_jobs_lines(
    jobs: &[JobSummary],
    width: u16,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for job in jobs.iter().take(4) {
        let mode = match job.lifecycle {
            JobLifecycle::Foreground => "fg",
            JobLifecycle::Background => "bg",
            JobLifecycle::Detached => "detached",
        };
        let status = match job.status {
            JobStatus::Running => "running",
            JobStatus::Cancelling => "cancelling",
            JobStatus::Finished => "finished",
        };
        let interactive = if job.interactive { "/interactive" } else { "" };
        let text = clip_cells(
            &format!("⚙ {mode} {} [{status}{interactive}] {}", job.id, job.label),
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
