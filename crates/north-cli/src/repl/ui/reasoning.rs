//! Pure rounded thinking/reasoning box builder (animated when live, Markdown when expanded).

use super::markdown::MarkdownDoc;
use super::paint::spinner_frame;
use crate::repl::state::ReasoningBlock;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::Theme;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Renders a rounded thinking box as styled lines fitting within `width` cells.
#[allow(
    clippy::too_many_lines,
    reason = "rounded border header, live preview, and expanded Markdown body"
)]
#[must_use]
pub(super) fn render_reasoning_lines(
    block: &ReasoningBlock,
    width: u16,
    theme: &Theme,
    live_elapsed: Option<&str>,
    anim_frame: usize,
    reduced_motion: bool,
) -> Vec<Line<'static>> {
    let w = usize::from(width);
    if w < 6 {
        return vec![Line::from(Span::styled(
            format!("thought ({} chars)", block.text.len()),
            Style::default().fg(theme.muted),
        ))];
    }
    let inner_w = w.saturating_sub(4);
    let border_style = Style::default().fg(if live_elapsed.is_some() {
        theme.accent
    } else {
        theme.muted
    });
    let arrow = if block.expanded { "▾" } else { "▸" };
    let header_label = if let Some(elapsed) = live_elapsed {
        let spin = if reduced_motion {
            "●"
        } else {
            spinner_frame(anim_frame)
        };
        if block.expanded {
            format!(" {spin} {arrow} Thinking · {elapsed} · ^R/click hide ")
        } else {
            format!(
                " {spin} {arrow} Thinking · {elapsed} · {} chars · ^R/click ",
                block.text.len()
            )
        }
    } else if block.expanded {
        let kind = if block.is_summary {
            "Thought summary"
        } else {
            "Thought"
        };
        format!(
            " {arrow} {kind} · {} chars · ^R/click hide ",
            block.text.len()
        )
    } else {
        let kind = if block.is_summary {
            "Thought summary"
        } else {
            "Thought"
        };
        format!(
            " {arrow} {kind} · {} chars · ^R/click expand ",
            block.text.len()
        )
    };
    let title_w = header_label.width().min(w.saturating_sub(4));
    let clipped_title = clip_cells(&header_label, title_w);
    let top_fill = w.saturating_sub(3).saturating_sub(clipped_title.width());
    let mut lines = Vec::new();
    lines.push(Line::from(vec![
        Span::styled("╭─", border_style),
        Span::styled(
            clipped_title,
            Style::default()
                .fg(if live_elapsed.is_some() {
                    theme.accent
                } else {
                    theme.muted
                })
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("{}╮", "─".repeat(top_fill)), border_style),
    ]));

    if block.expanded {
        let inner_u16 = u16::try_from(inner_w.max(1)).unwrap_or(1);
        let body = if block.text.is_empty() {
            MarkdownDoc::render_with_base(
                "_(waiting for reasoning summary...)_",
                inner_u16,
                theme,
                Style::default()
                    .fg(theme.muted)
                    .add_modifier(Modifier::ITALIC),
            )
        } else {
            MarkdownDoc::render_with_base(
                &block.text,
                inner_u16,
                theme,
                Style::default()
                    .fg(theme.muted)
                    .add_modifier(Modifier::ITALIC),
            )
        };
        for body_line in body.lines {
            let used = line_width(&body_line);
            let pad = inner_w.saturating_sub(used);
            let mut spans = vec![Span::styled("│ ", border_style)];
            spans.extend(body_line.spans);
            spans.push(Span::styled(format!("{} │", " ".repeat(pad)), border_style));
            lines.push(Line::from(spans));
        }
    } else if live_elapsed.is_some() && !block.text.is_empty() {
        let latest = block
            .text
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim();
        let preview = clip_cells(latest, inner_w);
        let pad = inner_w.saturating_sub(preview.width());
        lines.push(Line::from(vec![
            Span::styled("│ ", border_style),
            Span::styled(
                preview,
                Style::default()
                    .fg(theme.muted)
                    .add_modifier(Modifier::ITALIC),
            ),
            Span::styled(format!("{} │", " ".repeat(pad)), border_style),
        ]));
    }
    lines.push(Line::from(Span::styled(
        format!("╰{}╯", "─".repeat(w.saturating_sub(2))),
        border_style,
    )));
    lines
}

fn line_width(line: &Line<'_>) -> usize {
    line.spans
        .iter()
        .fold(0usize, |acc, s| acc.saturating_add(s.content.width()))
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
