//! Chronological transcript assembly with clickable reasoning, tool, and diff rows.

mod live;

use super::hit::{ClickTarget, RowHit, UiHitMap};
use super::paint::paint_line;
use super::{message, reasoning, tool};
use crate::repl::precedence::resolve_selection;
use crate::repl::state::{
    LiveStep, MessageVisibility, ReplState, ToolCardState, TranscriptEntry, TranscriptRole,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use std::collections::BTreeSet;
use terminalui::Theme;

pub(super) struct TranscriptRow {
    line: Line<'static>,
    row_target: Option<ClickTarget>,
    badge_target: Option<(u16, u16, ClickTarget)>,
}

impl TranscriptRow {
    fn plain(line: Line<'static>) -> Self {
        Self {
            line,
            row_target: None,
            badge_target: None,
        }
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "single chronological pass assembling entries, tools, live steps, scroll window, and hit map"
)]
pub(super) fn render_transcript(
    state: &ReplState,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
    hits: &mut UiHitMap,
) {
    if area.width < 3 || area.height == 0 {
        return;
    }
    let pad_x = 1u16;
    let content_w = area
        .width
        .saturating_sub(pad_x.saturating_mul(2))
        .saturating_sub(1);
    let mut rows: Vec<TranscriptRow> = Vec::new();
    let mut rendered_tools = BTreeSet::new();
    let push_gap = |rows: &mut Vec<TranscriptRow>| {
        if !rows.is_empty() {
            rows.push(TranscriptRow::plain(Line::default()));
        }
    };

    let live_tools: BTreeSet<&str> = state
        .execution
        .iter()
        .flat_map(|e| e.steps.iter())
        .filter_map(|s| match s {
            LiveStep::Tool(id) => Some(id.as_str()),
            _ => None,
        })
        .collect();

    for (entry_idx, entry) in state.transcript.iter().enumerate() {
        if entry.visibility != MessageVisibility::UserVisible {
            continue;
        }
        if entry.role == TranscriptRole::Tool {
            if let Some(card) = state.tools.get(&entry.id) {
                push_gap(&mut rows);
                rendered_tools.insert(entry.id.clone());
                push_tool_card(
                    &mut rows,
                    card,
                    content_w,
                    theme,
                    state.anim_frame,
                    state.config.ui.reduced_motion,
                );
            }
            continue;
        }
        push_gap(&mut rows);
        push_entry(
            &mut rows,
            entry_idx,
            entry,
            content_w,
            theme,
            state.anim_frame,
            state.config.ui.reduced_motion,
        );
    }

    let ordered_ids: Vec<&String> = if state.tool_order.is_empty() {
        state.tools.keys().collect()
    } else {
        state.tool_order.iter().collect()
    };
    for id in ordered_ids {
        if !rendered_tools.contains(id.as_str())
            && !live_tools.contains(id.as_str())
            && let Some(card) = state.tools.get(id)
        {
            push_gap(&mut rows);
            push_tool_card(
                &mut rows,
                card,
                content_w,
                theme,
                state.anim_frame,
                state.config.ui.reduced_motion,
            );
        }
    }

    if let Some(exec) = &state.execution {
        push_gap(&mut rows);
        live::push_live_execution(&mut rows, state, exec, content_w, theme);
    }

    let active_jobs: Vec<_> = state
        .shell_jobs
        .iter()
        .filter(|job| {
            let live = matches!(
                job.status.to_ascii_lowercase().as_str(),
                "running" | "started" | "detaching"
            );
            let owned = job
                .call_id
                .as_deref()
                .is_some_and(|cid| state.tools.contains_key(cid));
            live && owned
        })
        .cloned()
        .collect();
    if !active_jobs.is_empty() {
        push_gap(&mut rows);
        for line in tool::render_jobs_lines(&active_jobs, content_w, theme) {
            rows.push(TranscriptRow::plain(line));
        }
    }
    if rows.is_empty() {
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
        rows.push(TranscriptRow::plain(Line::from(Span::styled(
            model_hint,
            Style::default().fg(theme.muted),
        ))));
    }

    let view_h = usize::from(area.height);
    let total = rows.len();
    let max_scroll = total.saturating_sub(view_h);
    let scroll = state.scroll_from_bottom.min(max_scroll);
    let end = total.saturating_sub(scroll);
    let start = end.saturating_sub(view_h);
    let base_x = area.x.saturating_add(pad_x);
    for (row_idx, item) in rows.iter().skip(start).take(view_h).enumerate() {
        let y = area
            .y
            .saturating_add(u16::try_from(row_idx).unwrap_or(u16::MAX));
        paint_line(buf, base_x, y, content_w, &item.line);
        if let Some(target) = &item.row_target {
            hits.rows.push(RowHit {
                row: y,
                x_start: base_x,
                x_end: base_x.saturating_add(content_w),
                target: target.clone(),
            });
        }
        if let Some((bx0, bx1, badge)) = &item.badge_target {
            hits.rows.push(RowHit {
                row: y,
                x_start: base_x.saturating_add(*bx0),
                x_end: base_x.saturating_add(*bx1),
                target: badge.clone(),
            });
        }
    }

    if total > view_h {
        live::draw_scrollbar(buf, area, total, view_h, max_scroll, scroll, theme);
    }
}

fn push_entry(
    rows: &mut Vec<TranscriptRow>,
    entry_idx: usize,
    entry: &TranscriptEntry,
    width: u16,
    theme: &Theme,
    anim_frame: usize,
    reduced_motion: bool,
) {
    if entry.role != TranscriptRole::Assistant || entry.reasoning.is_empty() {
        for line in message::render_message_lines(entry, width, theme, anim_frame, reduced_motion) {
            rows.push(TranscriptRow::plain(line));
        }
        return;
    }
    rows.push(TranscriptRow::plain(Line::from(Span::styled(
        "◆ north",
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD),
    ))));
    for (block_idx, block) in entry.reasoning.iter().enumerate() {
        push_reasoning(
            rows,
            block,
            width,
            theme,
            None,
            anim_frame,
            reduced_motion,
            &ClickTarget::ToggleEntryReasoning {
                entry_idx,
                block_idx,
            },
        );
    }
    if !entry.text.is_empty() {
        for line in super::markdown::MarkdownDoc::render(&entry.text, width, theme).lines {
            rows.push(TranscriptRow::plain(line));
        }
    }
}

#[allow(clippy::too_many_arguments, reason = "reasoning box renderer args")]
pub(super) fn push_reasoning(
    rows: &mut Vec<TranscriptRow>,
    block: &crate::repl::state::ReasoningBlock,
    width: u16,
    theme: &Theme,
    elapsed: Option<&str>,
    anim_frame: usize,
    reduced_motion: bool,
    target: &ClickTarget,
) {
    for (idx, line) in
        reasoning::render_reasoning_lines(block, width, theme, elapsed, anim_frame, reduced_motion)
            .into_iter()
            .enumerate()
    {
        rows.push(TranscriptRow {
            line,
            row_target: (idx == 0).then(|| target.clone()),
            badge_target: None,
        });
    }
}

pub(super) fn push_tool_card(
    rows: &mut Vec<TranscriptRow>,
    card: &ToolCardState,
    width: u16,
    theme: &Theme,
    anim_frame: usize,
    reduced_motion: bool,
) {
    let rendered = tool::render_tool_card(card, width, theme, anim_frame, reduced_motion);
    for (idx, line) in rendered.lines.into_iter().enumerate() {
        let is_header = idx == 0;
        let badge_target = if is_header {
            rendered
                .diff_badge_cols
                .map(|(x0, x1)| (x0, x1, ClickTarget::OpenToolDiff(card.call_id.clone())))
        } else {
            None
        };
        rows.push(TranscriptRow {
            line,
            row_target: is_header.then(|| ClickTarget::ToggleTool(card.call_id.clone())),
            badge_target,
        });
    }
}
