//! Pure rounded composer box with inline visual chips, selection, and floating autocomplete.

mod autocomplete;
mod tokens;

pub(super) use autocomplete::render_autocomplete;

use super::paint::{draw_rounded_box, paint_line, spinner_frame};
use crate::repl::precedence::resolve_selection;
use crate::repl::state::{AttachmentStage, ReplState};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::Theme;
use tokens::build_visual_lines;

/// Computes the exact composer box height (`3..=8` rows).
#[must_use]
pub(super) fn composer_height(state: &ReplState, width: u16) -> u16 {
    let text_w = usize::from(width.saturating_sub(6)).max(1);
    let mut lines = 0usize;
    let has_legacy_atts = !state.attachments.is_empty() && state.draft.attachments().is_empty();
    if has_legacy_atts {
        lines = lines.saturating_add(1);
    }
    if state.draft.is_empty() && state.composer.is_empty() {
        lines = lines.saturating_add(1);
    } else {
        let theme = Theme::default();
        let (visual, _, _) = build_visual_lines(&state.draft, text_w, &theme);
        lines = lines.saturating_add(visual.len().max(1));
    }
    let h = lines.saturating_add(2).clamp(3, 8);
    u16::try_from(h).unwrap_or(3)
}

/// Renders the rounded composer box inside `area`, returning the terminal
/// cursor coordinate inside the input line when visible.
#[allow(
    clippy::too_many_lines,
    reason = "border title, inline chip pills, cursor-aware wrapped draft"
)]
pub(super) fn render_composer(
    state: &ReplState,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
) -> Option<(u16, u16)> {
    if area.width < 4 || area.height < 3 {
        return None;
    }
    let (border_color, title) = if let Some(exec) = &state.execution {
        let spin = if state.config.ui.reduced_motion {
            "●"
        } else {
            spinner_frame(state.anim_frame)
        };
        let label = format!(
            " {spin} {} · {} · Esc cancel ",
            exec.phase.label(),
            exec.elapsed_label()
        );
        (
            theme.accent,
            Some(Line::from(Span::styled(
                label,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))),
        )
    } else if !state.suggestions.is_empty() {
        let heading = if state.composer.trim_start().starts_with('/') {
            " commands "
        } else {
            " @file mentions "
        };
        (
            theme.primary,
            Some(Line::from(Span::styled(
                heading,
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ))),
        )
    } else {
        let agent = state
            .catalog
            .as_ref()
            .and_then(|cat| resolve_selection(&state.layers, cat).ok())
            .map_or_else(|| "north".to_owned(), |eff| eff.agent);
        let label = format!(" {agent} · Shift+Tab agent · @file · Ctrl+V paste ");
        (
            theme.primary,
            Some(Line::from(Span::styled(
                label,
                Style::default().fg(theme.muted),
            ))),
        )
    };

    let inner = draw_rounded_box(
        buf,
        area,
        Style::default().fg(border_color),
        theme.background,
        title,
    );
    let mut row_y = inner.y;
    let has_legacy_atts = !state.attachments.is_empty() && state.draft.attachments().is_empty();
    if has_legacy_atts && row_y < inner.bottom() {
        let chips = state
            .attachments
            .iter()
            .map(|att| {
                let st = match &att.stage {
                    AttachmentStage::Staged => "local",
                    AttachmentStage::Uploading { .. } => "uploading",
                    AttachmentStage::Uploaded { .. } => "uploaded",
                    AttachmentStage::Persisted { .. } => "persisted",
                    AttachmentStage::Failed { .. } => "failed",
                };
                format!("[{} · {} · {st}]", att.display_name(), att.mime)
            })
            .collect::<Vec<_>>()
            .join(" ");
        paint_line(
            buf,
            inner.x.saturating_add(1),
            row_y,
            inner.width.saturating_sub(2),
            &Line::from(Span::styled(chips, Style::default().fg(theme.accent))),
        );
        row_y = row_y.saturating_add(1);
    }

    let prompt_x = inner.x.saturating_add(1);
    let text_x = prompt_x.saturating_add(2);
    let text_w = inner.width.saturating_sub(4);
    let avail_rows = usize::from(inner.bottom().saturating_sub(row_y)).max(1);
    if text_w == 0 {
        return None;
    }
    paint_line(
        buf,
        prompt_x,
        row_y,
        2,
        &Line::from(Span::styled(
            "❯ ",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        )),
    );

    if state.draft.is_empty() && state.composer.is_empty() {
        paint_line(
            buf,
            text_x,
            row_y,
            text_w,
            &Line::from(Span::styled(
                "Message North, / for commands, or @ for files...",
                Style::default().fg(theme.muted),
            )),
        );
        return Some((text_x, row_y));
    }

    let (wrapped, cur_row, cur_col_w) =
        build_visual_lines(&state.draft, usize::from(text_w), theme);
    let skip = if cur_row >= avail_rows {
        cur_row.saturating_add(1).saturating_sub(avail_rows)
    } else {
        0
    };
    let mut cursor_pos = None;
    for (idx, line) in wrapped.into_iter().skip(skip).take(avail_rows).enumerate() {
        let abs_row = skip.saturating_add(idx);
        let y = row_y.saturating_add(u16::try_from(idx).unwrap_or(u16::MAX));
        if y >= inner.bottom() {
            break;
        }
        if abs_row == cur_row {
            let cx_off = u16::try_from(cur_col_w)
                .unwrap_or(u16::MAX)
                .min(text_w.saturating_sub(1));
            cursor_pos = Some((text_x.saturating_add(cx_off), y));
        }
        paint_line(buf, text_x, y, text_w, &Line::from(line.spans));
    }
    cursor_pos
}
