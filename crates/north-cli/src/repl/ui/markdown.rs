//! Full `CommonMark` + GFM Markdown renderer for assistant, user, and reasoning blocks.
//!
//! Adapted cleanly from `NorteCode`'s Markdown engine using `pulldown-cmark` and
//! `unicode-width`, rendering directly into styled `ratatui::text::Line`s.

mod table;
mod tags;
mod wrap;

use pulldown_cmark::{Event, Options, Parser};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use table::TableBuilder;
use terminalui::Theme;
use unicode_width::UnicodeWidthStr;

/// A rendered Markdown document ready for virtual scrolling and buffer painting.
#[derive(Clone, Debug, Default)]
pub struct MarkdownDoc {
    /// Styled wrapped lines constrained to the requested cell width.
    pub lines: Vec<Line<'static>>,
}

impl MarkdownDoc {
    /// Parses and wraps `text` into styled lines fitting within `width` cells.
    #[must_use]
    pub fn render(text: &str, width: u16, theme: &Theme) -> Self {
        Self::render_with_base(text, width, theme, Style::default().fg(theme.foreground))
    }

    /// Parses and wraps `text` using a custom `base` style (e.g. muted inside thinking boxes).
    #[must_use]
    pub fn render_with_base(text: &str, width: u16, theme: &Theme, base: Style) -> Self {
        let options = Options::ENABLE_TABLES
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_FOOTNOTES;
        let mut renderer = Renderer::new(width, theme, base);
        for event in Parser::new_ext(text, options) {
            renderer.event(event);
        }
        renderer.finish()
    }
}

struct Renderer<'a> {
    lines: Vec<Line<'static>>,
    line: Vec<Span<'static>>,
    base: Style,
    style: Style,
    styles: Vec<Style>,
    table: Option<TableBuilder>,
    list_stack: Vec<Option<u64>>,
    blockquote_depth: usize,
    preformatted: bool,
    width: usize,
    theme: &'a Theme,
}

impl<'a> Renderer<'a> {
    fn new(width: u16, theme: &'a Theme, base: Style) -> Self {
        Self {
            lines: Vec::new(),
            line: Vec::new(),
            base,
            style: base,
            styles: vec![base],
            table: None,
            list_stack: Vec::new(),
            blockquote_depth: 0,
            preformatted: false,
            width: usize::from(width).max(1),
            theme,
        }
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.append_text(&text),
            Event::Code(code) => {
                let code_style = Style::default()
                    .fg(self.theme.accent)
                    .bg(self.theme.secondary)
                    .add_modifier(Modifier::BOLD);
                self.start_style(code_style);
                self.append_text(&code);
                self.end_style();
            }
            Event::SoftBreak | Event::HardBreak => self.newline(),
            Event::Rule => {
                self.finish_line();
                self.lines.push(Line::from(Span::styled(
                    "─".repeat(self.width),
                    Style::default().fg(self.theme.muted),
                )));
            }
            Event::TaskListMarker(checked) => {
                let (glyph, color) = if checked {
                    ("☑ ", self.theme.success)
                } else {
                    ("☐ ", self.theme.muted)
                };
                self.start_style(Style::default().fg(color));
                self.append_text(glyph);
                self.end_style();
            }
            Event::FootnoteReference(label) => self.append_text(&format!("[^{label}]")),
            _ => {}
        }
    }

    pub(super) fn append_text(&mut self, text: &str) {
        if let Some(table) = self.table.as_mut()
            && table.in_cell
        {
            table.append(Span::styled(text.to_owned(), self.style));
            return;
        }
        for (idx, part) in text.split('\n').enumerate() {
            if idx > 0 {
                self.newline();
            }
            if !part.is_empty() {
                self.line.push(Span::styled(part.to_owned(), self.style));
            }
        }
    }

    pub(super) fn start_block(&mut self) {
        self.finish_line();
        if !self.lines.is_empty() && !self.lines.last().is_some_and(|l| l.spans.is_empty()) {
            self.lines.push(Line::default());
        }
    }

    pub(super) fn finish_line(&mut self) {
        if self.line.is_empty() {
            return;
        }
        let prefix = if self.preformatted {
            Some(("│ ", Style::default().fg(self.theme.muted)))
        } else if self.blockquote_depth > 0 {
            Some(("│ ", Style::default().fg(self.theme.primary)))
        } else {
            None
        };
        let prefix_w = prefix.as_ref().map_or(0, |(p, _)| p.width());
        let avail = self.width.saturating_sub(prefix_w).max(1);
        let wrapped = wrap::wrap_spans(&self.line, avail, self.preformatted);
        self.line.clear();
        for mut spans in wrapped {
            if let Some((p, ps)) = prefix {
                spans.insert(0, Span::styled(p.to_owned(), ps));
            }
            self.lines.push(Line::from(spans));
        }
    }

    fn newline(&mut self) {
        if self.line.is_empty() {
            self.lines.push(Line::default());
        } else {
            self.finish_line();
        }
    }

    pub(super) fn start_style(&mut self, style: Style) {
        self.styles.push(self.style);
        self.style = self.style.patch(style);
    }

    pub(super) fn end_style(&mut self) {
        self.style = self.styles.pop().unwrap_or(self.base);
    }

    fn finish(mut self) -> MarkdownDoc {
        self.finish_line();
        while self.lines.last().is_some_and(|l| l.spans.is_empty()) {
            let _ = self.lines.pop();
        }
        MarkdownDoc { lines: self.lines }
    }
}
