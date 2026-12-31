//! Block/inline style tag handlers for `MarkdownDoc`.

use super::Renderer;
use super::table::TableBuilder;
use pulldown_cmark::{CodeBlockKind, Tag, TagEnd};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

impl Renderer<'_> {
    pub(super) fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => self.start_block(),
            Tag::Heading { level, .. } => {
                self.start_block();
                let lvl = level as u8;
                let style = Style::default()
                    .fg(if lvl <= 2 {
                        self.theme.primary
                    } else {
                        self.theme.accent
                    })
                    .add_modifier(Modifier::BOLD)
                    .add_modifier(if lvl <= 2 {
                        Modifier::UNDERLINED
                    } else {
                        Modifier::empty()
                    });
                self.start_style(style);
            }
            Tag::Strong => self.start_style(Style::default().add_modifier(Modifier::BOLD)),
            Tag::Emphasis => self.start_style(Style::default().add_modifier(Modifier::ITALIC)),
            Tag::Strikethrough => {
                self.start_style(Style::default().add_modifier(Modifier::CROSSED_OUT));
            }
            Tag::Link { .. } => self.start_style(
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::UNDERLINED),
            ),
            Tag::CodeBlock(kind) => self.start_code_block(kind),
            Tag::BlockQuote(_) => {
                self.start_block();
                self.blockquote_depth = self.blockquote_depth.saturating_add(1);
                self.start_style(
                    Style::default()
                        .fg(self.theme.muted)
                        .add_modifier(Modifier::ITALIC),
                );
            }
            Tag::List(start) => {
                self.finish_line();
                self.list_stack.push(start);
            }
            Tag::Item => self.start_list_item(),
            Tag::Table(alignments) => {
                self.start_block();
                self.table = Some(TableBuilder::new(alignments));
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(table) = self.table.as_mut() {
                    table.start_row();
                }
            }
            Tag::TableCell => {
                if let Some(table) = self.table.as_mut() {
                    table.start_cell();
                }
            }
            Tag::Image { .. } => self.append_text("[image: "),
            _ => {}
        }
    }

    pub(super) fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Item => self.finish_line(),
            TagEnd::Heading(_) => {
                self.finish_line();
                self.end_style();
            }
            TagEnd::CodeBlock => {
                self.finish_line();
                self.preformatted = false;
                self.end_style();
                self.lines.push(Line::from(Span::styled(
                    "─".repeat(self.width),
                    Style::default().fg(self.theme.muted),
                )));
            }
            TagEnd::BlockQuote(_) => {
                self.finish_line();
                self.blockquote_depth = self.blockquote_depth.saturating_sub(1);
                self.end_style();
            }
            TagEnd::List(_) => {
                self.finish_line();
                let _ = self.list_stack.pop();
            }
            TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough | TagEnd::Link => {
                self.end_style();
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                if let Some(table) = self.table.as_mut() {
                    table.finish_row();
                }
            }
            TagEnd::TableCell => {
                if let Some(table) = self.table.as_mut() {
                    table.finish_cell();
                }
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    self.finish_line();
                    self.lines.extend(table.render(self.width, self.theme));
                }
            }
            TagEnd::Image => self.append_text("]"),
            _ => {}
        }
    }

    fn start_code_block(&mut self, kind: CodeBlockKind<'_>) {
        self.start_block();
        self.preformatted = true;
        let lang = match kind {
            CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or("").to_owned(),
            CodeBlockKind::Indented => String::new(),
        };
        let label = if lang.is_empty() {
            "───".to_owned()
        } else {
            format!("─ {lang} ")
        };
        let fill = self.width.saturating_sub(label.width());
        self.lines.push(Line::from(Span::styled(
            format!("{label}{}", "─".repeat(fill)),
            Style::default().fg(self.theme.muted),
        )));
        self.start_style(Style::default().fg(self.theme.accent));
    }

    fn start_list_item(&mut self) {
        self.finish_line();
        let indent = "  ".repeat(self.list_stack.len().saturating_sub(1));
        let bullet = match self.list_stack.last_mut() {
            Some(Some(num)) => {
                let out = format!("{indent}{num}. ");
                *num = num.saturating_add(1);
                out
            }
            _ => format!("{indent}• "),
        };
        self.start_style(Style::default().fg(self.theme.primary));
        self.append_text(&bullet);
        self.end_style();
    }
}
