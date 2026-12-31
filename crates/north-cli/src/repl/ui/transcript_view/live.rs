//! Live streaming step rendering and scrollbar rail split from `transcript_view.rs`.

use super::{TranscriptRow, push_reasoning, push_tool_card};
use crate::repl::state::{ActiveExecutionState, LiveStep, ReplState};
use crate::repl::ui::{ClickTarget, markdown, message};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::Theme;

pub(super) fn push_live_execution(
    rows: &mut Vec<TranscriptRow>,
    state: &ReplState,
    exec: &ActiveExecutionState,
    content_w: u16,
    theme: &Theme,
) {
    let elapsed = exec.elapsed_label();
    rows.push(TranscriptRow::plain(Line::from(Span::styled(
        "◆ north",
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD),
    ))));
    if exec.steps.is_empty() {
        for block in &exec.reasoning {
            push_reasoning(
                rows,
                block,
                content_w,
                theme,
                Some(&elapsed),
                state.anim_frame,
                state.config.ui.reduced_motion,
                &ClickTarget::ToggleLiveReasoning {
                    block_idx: block.index,
                },
            );
        }
        if !exec.text.is_empty() {
            for line in message::render_streaming_text(
                &exec.text,
                content_w,
                theme,
                state.anim_frame,
                state.config.ui.reduced_motion,
            ) {
                rows.push(TranscriptRow::plain(line));
            }
        }
        return;
    }
    let last_text_idx = exec
        .steps
        .iter()
        .rposition(|s| matches!(s, LiveStep::Text(_)));
    for (step_idx, step) in exec.steps.iter().enumerate() {
        match step {
            LiveStep::Reasoning(idx) => {
                if let Some(block) = exec.reasoning.iter().find(|b| b.index == *idx) {
                    push_reasoning(
                        rows,
                        block,
                        content_w,
                        theme,
                        Some(&elapsed),
                        state.anim_frame,
                        state.config.ui.reduced_motion,
                        &ClickTarget::ToggleLiveReasoning { block_idx: *idx },
                    );
                }
            }
            LiveStep::Text(chunk) => {
                let lines = if Some(step_idx) == last_text_idx {
                    message::render_streaming_text(
                        chunk,
                        content_w,
                        theme,
                        state.anim_frame,
                        state.config.ui.reduced_motion,
                    )
                } else {
                    markdown::MarkdownDoc::render(chunk, content_w, theme).lines
                };
                for line in lines {
                    rows.push(TranscriptRow::plain(line));
                }
            }
            LiveStep::Tool(call_id) => {
                if let Some(card) = state.tools.get(call_id) {
                    push_tool_card(
                        rows,
                        card,
                        content_w,
                        theme,
                        state.anim_frame,
                        state.config.ui.reduced_motion,
                    );
                }
            }
        }
    }
}

pub(super) fn draw_scrollbar(
    buf: &mut Buffer,
    area: Rect,
    total: usize,
    view_h: usize,
    max_scroll: usize,
    scroll: usize,
    theme: &Theme,
) {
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
