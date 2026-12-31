//! Exact-constraint vertical layout renderer (Header | Transcript | Composer | Footer).

use super::paint::{fill_rect, paint_line, spinner_frame};
use super::{composer, footer, message, overlays, reasoning, tool};
use crate::repl::config::{ThemeName, resolve_theme};
use crate::repl::precedence::resolve_selection;
use crate::repl::state::{MessageVisibility, ReplState, SessionStatus};
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::{Text, Tree, node};
use unicode_width::UnicodeWidthStr;

/// Minimal `terminalui::Tree` shim retained for callers expecting a tree handle.
#[must_use]
pub fn build_tree(state: &ReplState, _area: Rect) -> Tree {
    let label = format!("North REPL ({} messages)", state.transcript.len());
    Tree::new(node("root", Text::new(label)))
}

/// Renders [`ReplState`] purely into `buf` inside `area` (zero I/O, zero panics).
pub fn render_state(state: &ReplState, area: Rect, buf: &mut Buffer) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let theme = resolve_theme(&state.config.ui, &state.config.ui.theme)
        .unwrap_or_else(|_| ThemeName::Dark.palette());
    fill_rect(buf, area, theme.background);

    let comp_h = composer::composer_height(state, area.width).min(area.height.saturating_sub(2));
    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(comp_h),
        Constraint::Length(1),
    ])
    .split(area);

    let (Some(&header_area), Some(&transcript_area), Some(&composer_area), Some(&footer_area)) =
        (chunks.first(), chunks.get(1), chunks.get(2), chunks.get(3))
    else {
        return;
    };

    render_header(state, header_area, buf, &theme);
    render_transcript(state, transcript_area, buf, &theme);
    composer::render_composer(state, composer_area, buf, &theme);
    footer::render_footer(state, footer_area, buf, &theme);
    composer::render_autocomplete(state, composer_area, buf, &theme);
    overlays::render_toast(state, area, buf, &theme);
    overlays::render_overlay(state, area, buf, &theme);
}

fn render_header(state: &ReplState, area: Rect, buf: &mut Buffer, theme: &terminalui::Theme) {
    fill_rect(buf, area, theme.secondary);
    let mut left = vec![Span::styled(
        " ◆ North REPL",
        Style::default()
            .fg(theme.primary)
            .bg(theme.secondary)
            .add_modifier(Modifier::BOLD),
    )];
    if let Some(sid) = state.conversation.session_id.as_deref() {
        let short = sid.get(..8).unwrap_or(sid);
        left.push(Span::styled(
            format!(" · sess:{short}"),
            Style::default().fg(theme.muted).bg(theme.secondary),
        ));
    }
    if let Some(cid) = state.conversation.conversation_id.as_deref() {
        let short = cid.get(..8).unwrap_or(cid);
        left.push(Span::styled(
            format!(" · conv:{short}"),
            Style::default().fg(theme.muted).bg(theme.secondary),
        ));
    }
    let right_text = if let Some(exec) = &state.execution {
        let spin = if state.config.ui.reduced_motion {
            "●"
        } else {
            spinner_frame(state.anim_frame)
        };
        format!("{spin} {} {} ", exec.phase.label(), exec.elapsed_label())
    } else {
        let status = match &state.conversation.status {
            SessionStatus::Connected => "ready ",
            SessionStatus::Connecting => "connecting ",
            SessionStatus::Disconnected => "offline ",
            SessionStatus::Denied(_) => "denied ",
            SessionStatus::Error(_) => "error ",
        };
        status.to_owned()
    };
    let right_color = if state.execution.is_some() {
        theme.accent
    } else if matches!(state.conversation.status, SessionStatus::Connected) {
        theme.success
    } else {
        theme.warning
    };
    let right_w = u16::try_from(right_text.width())
        .unwrap_or(u16::MAX)
        .min(area.width);
    paint_line(
        buf,
        area.x,
        area.y,
        area.width.saturating_sub(right_w),
        &Line::from(left),
    );
    paint_line(
        buf,
        area.right().saturating_sub(right_w),
        area.y,
        right_w,
        &Line::from(Span::styled(
            right_text,
            Style::default()
                .fg(right_color)
                .bg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        )),
    );
}

#[allow(
    clippy::too_many_lines,
    reason = "assembles transcript lines, scrolling window, and scrollbar rail"
)]
fn render_transcript(state: &ReplState, area: Rect, buf: &mut Buffer, theme: &terminalui::Theme) {
    if area.width < 3 || area.height == 0 {
        return;
    }
    let pad_x = 1u16;
    let content_w = area
        .width
        .saturating_sub(pad_x.saturating_mul(2))
        .saturating_sub(1);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let push_gap = |lines: &mut Vec<Line<'static>>| {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
    };

    for entry in &state.transcript {
        if entry.visibility == MessageVisibility::UserVisible {
            push_gap(&mut lines);
            lines.extend(message::render_message_lines(
                entry,
                content_w,
                theme,
                state.anim_frame,
                state.config.ui.reduced_motion,
            ));
        }
    }
    for card in state.tools.values() {
        push_gap(&mut lines);
        lines.extend(tool::render_tool_lines(
            card,
            content_w,
            theme,
            state.anim_frame,
            state.config.ui.reduced_motion,
        ));
    }
    if let Some(exec) = &state.execution {
        push_gap(&mut lines);
        lines.push(Line::from(Span::styled(
            "◆ north",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )));
        let elapsed = exec.elapsed_label();
        for block in &exec.reasoning {
            lines.extend(reasoning::render_reasoning_lines(
                block,
                content_w,
                theme,
                Some(&elapsed),
                state.anim_frame,
                state.config.ui.reduced_motion,
            ));
        }
        if !exec.text.is_empty() {
            lines.extend(message::render_streaming_text(
                &exec.text,
                content_w,
                theme,
                state.anim_frame,
                state.config.ui.reduced_motion,
            ));
        }
    }
    if !state.shell_jobs.is_empty() {
        push_gap(&mut lines);
        lines.extend(tool::render_jobs_lines(&state.shell_jobs, content_w, theme));
    }
    if lines.is_empty() {
        let model_hint = state
            .catalog
            .as_ref()
            .and_then(|cat| resolve_selection(&state.layers, cat).ok())
            .map_or_else(
                || "Type a prompt or press / to browse commands.".to_owned(),
                |eff| {
                    format!(
                        "Connected to {}/{} · Type a prompt or / for commands.",
                        eff.binding.provider, eff.binding.model
                    )
                },
            );
        lines.push(Line::from(Span::styled(
            model_hint,
            Style::default().fg(theme.muted),
        )));
    }

    let view_h = usize::from(area.height);
    let total = lines.len();
    let max_scroll = total.saturating_sub(view_h);
    let scroll = state.scroll_from_bottom.min(max_scroll);
    let end = total.saturating_sub(scroll);
    let start = end.saturating_sub(view_h);
    for (row_idx, line) in lines.iter().skip(start).take(view_h).enumerate() {
        let y = area
            .y
            .saturating_add(u16::try_from(row_idx).unwrap_or(u16::MAX));
        paint_line(buf, area.x.saturating_add(pad_x), y, content_w, line);
    }

    if total > view_h {
        let rail_x = area.right().saturating_sub(1);
        let thumb_h = view_h
            .saturating_mul(view_h)
            .checked_div(total)
            .unwrap_or(1)
            .max(1);
        let track = view_h.saturating_sub(thumb_h);
        let thumb_top = if max_scroll == 0 {
            0
        } else {
            max_scroll
                .saturating_sub(scroll)
                .saturating_mul(track)
                .checked_div(max_scroll)
                .unwrap_or(0)
        };
        for row in 0..view_h {
            let y = area
                .y
                .saturating_add(u16::try_from(row).unwrap_or(u16::MAX));
            let in_thumb = row >= thumb_top && row < thumb_top.saturating_add(thumb_h);
            let sym = if in_thumb { "┃" } else { "│" };
            let color = if in_thumb { theme.accent } else { theme.muted };
            if let Some(cell) = buf.cell_mut((rail_x, y)) {
                cell.set_symbol(sym);
                cell.set_style(Style::default().fg(color));
            }
        }
    }
}
