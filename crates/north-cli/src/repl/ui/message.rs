//! Pure boxed message rendering with full Markdown support across user and assistant roles.

use super::markdown::MarkdownDoc;
use super::reasoning::render_reasoning_lines;
use crate::repl::state::{TranscriptEntry, TranscriptRole};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::Theme;
use unicode_width::UnicodeWidthStr;

/// Renders one visible transcript entry into styled lines within `width` display cells.
#[must_use]
pub(super) fn render_message_lines(
    entry: &TranscriptEntry,
    width: u16,
    theme: &Theme,
    anim_frame: usize,
    reduced_motion: bool,
) -> Vec<Line<'static>> {
    match entry.role {
        TranscriptRole::User => render_user_box(&entry.text, width, theme),
        TranscriptRole::Assistant => {
            render_assistant_block(entry, width, theme, anim_frame, reduced_motion)
        }
        TranscriptRole::Extension => {
            render_notice_box("extension", &entry.text, width, theme, theme.success)
        }
        TranscriptRole::System => {
            render_notice_box("system", &entry.text, width, theme, theme.warning)
        }
        TranscriptRole::Tool => Vec::new(),
    }
}

fn render_user_box(text: &str, width: u16, theme: &Theme) -> Vec<Line<'static>> {
    let w = usize::from(width);
    let inner_w = w.saturating_sub(4).max(1);
    let bg = theme.secondary;
    let bar = Style::default()
        .fg(theme.primary)
        .bg(bg)
        .add_modifier(Modifier::BOLD);
    let base = Style::default().fg(theme.foreground).bg(bg);
    let doc = MarkdownDoc::render_with_base(text, u16::try_from(inner_w).unwrap_or(1), theme, base);

    let mut out = Vec::new();
    let header_pad = inner_w.saturating_sub("you".len());
    out.push(Line::from(vec![
        Span::styled("▌ ", bar),
        Span::styled(
            "you",
            Style::default()
                .fg(theme.primary)
                .bg(bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" ".repeat(header_pad.saturating_add(2)), base),
    ]));
    for line in doc.lines {
        let used = line
            .spans
            .iter()
            .fold(0usize, |acc, s| acc.saturating_add(s.content.width()));
        let pad = inner_w.saturating_sub(used);
        let mut spans = vec![Span::styled("▌ ", bar)];
        for mut span in line.spans {
            span.style = span.style.bg(bg);
            spans.push(span);
        }
        spans.push(Span::styled(" ".repeat(pad.saturating_add(2)), base));
        out.push(Line::from(spans));
    }
    out
}

fn render_assistant_block(
    entry: &TranscriptEntry,
    width: u16,
    theme: &Theme,
    anim_frame: usize,
    reduced_motion: bool,
) -> Vec<Line<'static>> {
    let mut out = vec![Line::from(vec![Span::styled(
        "◆ north",
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD),
    )])];
    for block in &entry.reasoning {
        out.extend(render_reasoning_lines(
            block,
            width,
            theme,
            None,
            anim_frame,
            reduced_motion,
        ));
    }
    if !entry.text.is_empty() {
        let doc = MarkdownDoc::render(&entry.text, width, theme);
        out.extend(doc.lines);
    }
    out
}

/// Renders live streaming assistant Markdown + blinking caret.
#[must_use]
pub(super) fn render_streaming_text(
    text: &str,
    width: u16,
    theme: &Theme,
    anim_frame: usize,
    reduced_motion: bool,
) -> Vec<Line<'static>> {
    let mut doc = MarkdownDoc::render(text, width, theme);
    let caret_on = reduced_motion || (anim_frame / 8).is_multiple_of(2);
    let caret = Span::styled(
        "▍",
        Style::default()
            .fg(if caret_on { theme.accent } else { theme.muted })
            .add_modifier(Modifier::BOLD),
    );
    if let Some(last) = doc.lines.last_mut() {
        last.spans.push(caret);
    } else {
        doc.lines.push(Line::from(caret));
    }
    doc.lines
}

fn render_notice_box(
    label: &str,
    text: &str,
    width: u16,
    theme: &Theme,
    color: ratatui::style::Color,
) -> Vec<Line<'static>> {
    let inner_w = usize::from(width).saturating_sub(4).max(1);
    let doc = MarkdownDoc::render_with_base(
        text,
        u16::try_from(inner_w).unwrap_or(1),
        theme,
        Style::default().fg(theme.muted),
    );
    let mut out = vec![Line::from(vec![
        Span::styled("│ ", Style::default().fg(color)),
        Span::styled(
            label.to_owned(),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
    ])];
    for line in doc.lines {
        let mut spans = vec![Span::styled("│ ", Style::default().fg(color))];
        spans.extend(line.spans);
        out.push(Line::from(spans));
    }
    out
}
