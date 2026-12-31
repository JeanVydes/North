//! Responsive Markdown table renderer (grid when wide, stacked `header: value` when narrow).

use super::wrap::spans_width;
use pulldown_cmark::Alignment;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::Theme;

pub(in crate::repl::ui::markdown) struct TableBuilder {
    alignments: Vec<Alignment>,
    rows: Vec<Vec<Vec<Span<'static>>>>,
    row: Vec<Vec<Span<'static>>>,
    cell: Vec<Span<'static>>,
    pub(super) in_cell: bool,
}

impl TableBuilder {
    pub(super) fn new(alignments: Vec<Alignment>) -> Self {
        Self {
            alignments,
            rows: Vec::new(),
            row: Vec::new(),
            cell: Vec::new(),
            in_cell: false,
        }
    }

    pub(super) fn start_row(&mut self) {
        self.row.clear();
    }

    pub(super) fn start_cell(&mut self) {
        self.cell.clear();
        self.in_cell = true;
    }

    pub(super) fn append(&mut self, span: Span<'static>) {
        self.cell.push(span);
    }

    pub(super) fn finish_cell(&mut self) {
        self.in_cell = false;
        self.row.push(std::mem::take(&mut self.cell));
    }

    pub(super) fn finish_row(&mut self) {
        if !self.row.is_empty() {
            self.rows.push(std::mem::take(&mut self.row));
        }
    }

    pub(super) fn render(self, width: usize, theme: &Theme) -> Vec<Line<'static>> {
        let cols = self.rows.iter().map(Vec::len).max().unwrap_or(0);
        if cols == 0 {
            return Vec::new();
        }
        let mut col_widths = vec![0usize; cols];
        for row in &self.rows {
            for (idx, cell) in row.iter().enumerate() {
                if let Some(slot) = col_widths.get_mut(idx) {
                    *slot = (*slot).max(spans_width(cell));
                }
            }
        }
        let sep_w = cols.saturating_sub(1).saturating_mul(3);
        let natural = col_widths
            .iter()
            .fold(sep_w, |acc, w| acc.saturating_add(*w));
        if natural > width && width < cols.saturating_mul(10) {
            return self.render_stacked(theme);
        }
        if natural > width {
            let avail = width.saturating_sub(sep_w).max(cols);
            let each = avail.checked_div(cols).unwrap_or(3).max(3);
            for slot in &mut col_widths {
                *slot = (*slot).min(each);
            }
        }
        let mut out = Vec::new();
        let border = Style::default().fg(theme.muted);
        for (r_idx, row) in self.rows.iter().enumerate() {
            let mut line_spans = Vec::new();
            for (c_idx, &w) in col_widths.iter().enumerate() {
                if c_idx > 0 {
                    line_spans.push(Span::styled(" │ ", border));
                }
                let cell = row.get(c_idx).map_or(&[][..], Vec::as_slice);
                let align = self
                    .alignments
                    .get(c_idx)
                    .copied()
                    .unwrap_or(Alignment::None);
                line_spans.extend(pad_cell(cell, w, align, r_idx == 0, theme));
            }
            out.push(Line::from(line_spans));
            if r_idx == 0 {
                let mut rule = String::new();
                for (c_idx, &w) in col_widths.iter().enumerate() {
                    if c_idx > 0 {
                        rule.push_str("─┼─");
                    }
                    rule.push_str(&"─".repeat(w));
                }
                out.push(Line::from(Span::styled(rule, border)));
            }
        }
        out
    }

    fn render_stacked(self, theme: &Theme) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        let header = self.rows.first();
        for row in self.rows.iter().skip(1) {
            for (c_idx, cell) in row.iter().enumerate() {
                let mut spans = Vec::new();
                if let Some(h) = header.and_then(|r| r.get(c_idx)) {
                    let label: String = h.iter().map(|s| s.content.as_ref()).collect();
                    spans.push(Span::styled(
                        format!("{label}: "),
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    ));
                }
                spans.extend(cell.iter().cloned());
                out.push(Line::from(spans));
            }
            out.push(Line::from(Span::styled(
                "───",
                Style::default().fg(theme.muted),
            )));
        }
        out
    }
}

fn pad_cell(
    cell: &[Span<'static>],
    width: usize,
    align: Alignment,
    is_header: bool,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let mut text = String::new();
    let mut used = 0usize;
    for span in cell {
        for ch in span.content.chars() {
            let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
            if used.saturating_add(cw) > width {
                break;
            }
            text.push(ch);
            used = used.saturating_add(cw);
        }
    }
    let pad = width.saturating_sub(used);
    let (left, right) = match align {
        Alignment::Right => (pad, 0),
        Alignment::Center => (pad / 2, pad.saturating_sub(pad / 2)),
        Alignment::None | Alignment::Left => (0, pad),
    };
    let mut style = Style::default().fg(theme.foreground);
    if is_header {
        style = style.fg(theme.primary).add_modifier(Modifier::BOLD);
    }
    let mut out = Vec::new();
    if left > 0 {
        out.push(Span::styled(" ".repeat(left), style));
    }
    out.push(Span::styled(text, style));
    if right > 0 {
        out.push(Span::styled(" ".repeat(right), style));
    }
    out
}
