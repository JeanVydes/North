//! Unicode display-cell-aware wrapping for styled Markdown lines.

use ratatui::style::Style;
use ratatui::text::Span;
use unicode_width::UnicodeWidthChar;

type Cell = (char, Style);

/// Wraps `spans` to at most `width` terminal display cells.
///
/// Preformatted blocks preserve leading indentation and expand tabs; prose wraps
/// on word boundaries.
pub(super) fn wrap_spans(
    spans: &[Span<'static>],
    width: usize,
    preformatted: bool,
) -> Vec<Vec<Span<'static>>> {
    let width = width.max(1);
    let mut out = Vec::new();
    let mut current = Vec::<Cell>::new();
    let mut cells = 0usize;

    let flush = |out: &mut Vec<Vec<Span<'static>>>, current: &mut Vec<Cell>| {
        let mut line: Vec<Span<'static>> = Vec::new();
        for &(ch, style) in current.iter() {
            if let Some(last) = line.last_mut()
                && last.style == style
            {
                last.content.to_mut().push(ch);
            } else {
                line.push(Span::styled(ch.to_string(), style));
            }
        }
        out.push(line);
        current.clear();
    };

    let put = |cell: Cell,
               out: &mut Vec<Vec<Span<'static>>>,
               current: &mut Vec<Cell>,
               cells: &mut usize| {
        let w = cell.0.width().unwrap_or(0);
        if *cells > 0 && cells.saturating_add(w) > width {
            flush(out, current);
            *cells = 0;
        }
        current.push(cell);
        *cells = cells.saturating_add(w);
    };

    let mut iter = spans
        .iter()
        .flat_map(|span| span.content.chars().map(move |ch| (ch, span.style)))
        .peekable();
    let mut separator: Option<Cell> = None;
    let mut word = Vec::<Cell>::new();

    while let Some(cell) = iter.next() {
        if cell.0 == '\n' {
            flush(&mut out, &mut current);
            cells = 0;
            separator = None;
            continue;
        }
        if preformatted {
            if cell.0 == '\t' {
                let count = 4usize.saturating_sub(cells % 4);
                for _ in 0..count {
                    put((' ', cell.1), &mut out, &mut current, &mut cells);
                }
            } else {
                put(cell, &mut out, &mut current, &mut cells);
            }
            continue;
        }
        if cell.0.is_whitespace() {
            separator = Some((' ', cell.1));
            continue;
        }
        word.clear();
        word.push(cell);
        while iter.peek().is_some_and(|next| !next.0.is_whitespace()) {
            if let Some(next) = iter.next() {
                word.push(next);
            }
        }
        let word_w = word.iter().fold(0usize, |acc, c| {
            acc.saturating_add(c.0.width().unwrap_or(0))
        });
        if !current.is_empty() {
            if cells
                .saturating_add(usize::from(separator.is_some()))
                .saturating_add(word_w)
                > width
            {
                flush(&mut out, &mut current);
                cells = 0;
            } else if let Some(sep) = separator {
                put(sep, &mut out, &mut current, &mut cells);
            }
        }
        separator = None;
        for &c in &word {
            put(c, &mut out, &mut current, &mut cells);
        }
    }
    flush(&mut out, &mut current);
    out
}

/// Computes display width of a slice of styled spans.
pub(super) fn spans_width(spans: &[Span<'_>]) -> usize {
    spans.iter().fold(0usize, |acc, s| {
        acc.saturating_add(unicode_width::UnicodeWidthStr::width(s.content.as_ref()))
    })
}
