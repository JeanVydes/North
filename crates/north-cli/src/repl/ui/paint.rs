//! Crisp low-level `ratatui::buffer::Buffer` painting primitives for boxed REPL chrome.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use unicode_width::UnicodeWidthStr;

const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Returns the Braille spinner glyph for `frame`.
#[must_use]
pub(super) fn spinner_frame(frame: usize) -> &'static str {
    let idx = frame.checked_rem(SPINNER_FRAMES.len()).unwrap_or(0);
    SPINNER_FRAMES.get(idx).copied().unwrap_or("⠋")
}

/// Fills every cell in `area` with spaces styled in `bg` (and optional `fg`).
pub(super) fn fill_rect(buf: &mut Buffer, area: Rect, bg: Color) {
    let style = Style::default().bg(bg);
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_symbol(" ");
                cell.set_style(style);
            }
        }
    }
}

/// Draws a rounded border box (`╭─ title ─╮` / `│` / `╰───╯`) and returns its inner `Rect`.
pub(super) fn draw_rounded_box(
    buf: &mut Buffer,
    area: Rect,
    border_style: Style,
    bg: Color,
    title: Option<Line<'_>>,
) -> Rect {
    if area.width < 2 || area.height < 2 {
        return area;
    }
    fill_rect(buf, area, bg);
    let left = area.x;
    let right = area.right().saturating_sub(1);
    let top = area.y;
    let bottom = area.bottom().saturating_sub(1);

    set_sym(buf, left, top, "╭", border_style);
    set_sym(buf, right, top, "╮", border_style);
    set_sym(buf, left, bottom, "╰", border_style);
    set_sym(buf, right, bottom, "╯", border_style);
    for x in left.saturating_add(1)..right {
        set_sym(buf, x, top, "─", border_style);
        set_sym(buf, x, bottom, "─", border_style);
    }
    for y in top.saturating_add(1)..bottom {
        set_sym(buf, left, y, "│", border_style);
        set_sym(buf, right, y, "│", border_style);
    }
    if let Some(title_line) = title {
        let max_w = area.width.saturating_sub(4);
        if max_w > 0 {
            paint_line(buf, left.saturating_add(2), top, max_w, &title_line);
        }
    }
    Rect::new(
        left.saturating_add(1),
        top.saturating_add(1),
        area.width.saturating_sub(2),
        area.height.saturating_sub(2),
    )
}

/// Paints a single styled `Line` starting at `(x, y)` clipped to `max_width` cells.
pub(super) fn paint_line(buf: &mut Buffer, x: u16, y: u16, max_width: u16, line: &Line<'_>) {
    if max_width == 0 || y >= buf.area.bottom() {
        return;
    }
    let mut col = 0u16;
    for span in &line.spans {
        if col >= max_width {
            break;
        }
        let avail = usize::from(max_width.saturating_sub(col));
        let draw_x = x.saturating_add(col);
        if draw_x >= buf.area.right() {
            break;
        }
        buf.set_stringn(draw_x, y, span.content.as_ref(), avail, span.style);
        let w = u16::try_from(span.content.width()).unwrap_or(u16::MAX);
        col = col.saturating_add(w);
    }
}

/// Builds a compact inline Unicode progress gauge (e.g. `███░░░░░`).
pub(super) fn inline_gauge(ratio: f64, width: usize) -> String {
    let clamped = ratio.clamp(0.0, 1.0);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "ratio is clamped to [0.0, 1.0] and width is tiny (<= 16)"
    )]
    let filled = (clamped * width as f64).round() as usize;
    let empty = width.saturating_sub(filled);
    format!("{}{}", "█".repeat(filled), "░".repeat(empty))
}

/// Wraps a plain message into lines of at most `width` cells.
pub(super) fn wrap_plain(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for raw_line in text.lines() {
        let mut cur = String::new();
        let mut used = 0usize;
        for word in raw_line.split_whitespace() {
            let ww = word.width();
            if !cur.is_empty() && used.saturating_add(1).saturating_add(ww) > width {
                out.push(std::mem::take(&mut cur));
                used = 0;
            }
            if !cur.is_empty() {
                cur.push(' ');
                used = used.saturating_add(1);
            }
            cur.push_str(word);
            used = used.saturating_add(ww);
        }
        out.push(cur);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn set_sym(buf: &mut Buffer, x: u16, y: u16, sym: &str, style: Style) {
    if let Some(cell) = buf.cell_mut((x, y)) {
        cell.set_symbol(sym);
        cell.set_style(style);
    }
}
