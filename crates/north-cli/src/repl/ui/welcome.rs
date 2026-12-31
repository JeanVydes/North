//! Rich `CommandCode` / `NorteCode` inspired empty-state Welcome Hero.

use super::hit::{ClickTarget, RowHit, UiHitMap};
use super::paint::{draw_rounded_box, paint_line};
use crate::repl::precedence::resolve_selection;
use crate::repl::state::ReplState;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use terminalui::Theme;
use unicode_width::UnicodeWidthStr;

const EMBLEMS: [&str; 4] = ["◇", "◈", "◆", "◈"];

/// Renders the centered Welcome Hero inside `area` when the transcript is empty.
///
/// Returns `true` when the hero rendered; returns `false` on compact viewports so
/// the caller can emit a 1-line hint instead.
#[allow(
    clippy::too_many_lines,
    reason = "single centered hero card with emblem, metadata, chips, and clickable recents"
)]
pub(super) fn render_welcome(
    state: &ReplState,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
    hits: &mut UiHitMap,
) -> bool {
    if area.width < 44 || area.height < 10 {
        return false;
    }
    let recents_count = state.known_conversations.len().min(4);
    let desired_h = u16::try_from(9usize.saturating_add(if recents_count > 0 {
        recents_count.saturating_add(2)
    } else {
        0
    }))
    .unwrap_or(10)
    .min(area.height.saturating_sub(2));
    let desired_w = area.width.saturating_sub(4).min(76);
    let x = area
        .x
        .saturating_add(area.width.saturating_sub(desired_w) / 2);
    let y = area
        .y
        .saturating_add(area.height.saturating_sub(desired_h) / 2);
    let rect = Rect::new(x, y, desired_w, desired_h);
    let inner = draw_rounded_box(
        buf,
        rect,
        Style::default().fg(theme.primary),
        theme.secondary,
        Some(Line::from(Span::styled(
            " North Interactive ",
            Style::default()
                .fg(theme.primary)
                .bg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        ))),
    );
    if inner.height < 5 || inner.width < 20 {
        return false;
    }
    let emblem = if state.config.ui.reduced_motion {
        "◈"
    } else {
        EMBLEMS
            .get((state.anim_frame / 6).checked_rem(4).unwrap_or(0))
            .copied()
            .unwrap_or("◈")
    };
    let cwd_name = std::env::current_dir()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "workspace".to_owned());
    let summary = state
        .catalog
        .as_ref()
        .and_then(|cat| resolve_selection(&state.layers, cat).ok())
        .map_or_else(
            || format!("delivery:{}", state.config.session.delivery.as_str()),
            |eff| {
                let ctx = eff
                    .binding
                    .max_context
                    .map_or_else(|| "n/a".to_owned(), format_compact_ctx);
                format!(
                    "{} · {}/{} · ctx:{ctx} · {}",
                    eff.agent,
                    eff.binding.provider,
                    eff.binding.model,
                    state.config.session.delivery.as_str()
                )
            },
        );

    let mut cy = inner.y;
    paint_centered(
        buf,
        inner,
        cy,
        &Line::from(vec![
            Span::styled(
                format!("{emblem}  "),
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "NORTH",
                Style::default()
                    .fg(theme.primary)
                    .bg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  ·  {cwd_name}"),
                Style::default().fg(theme.muted).bg(theme.secondary),
            ),
        ]),
    );
    cy = cy.saturating_add(2);
    if cy < inner.bottom() {
        paint_centered(
            buf,
            inner,
            cy,
            &Line::from(Span::styled(
                summary,
                Style::default().fg(theme.foreground).bg(theme.secondary),
            )),
        );
        cy = cy.saturating_add(1);
    }
    if cy < inner.bottom() {
        paint_centered(
            buf,
            inner,
            cy,
            &Line::from(Span::styled(
                "Type a prompt, / for commands, @ to mention a file, or /attach <path>",
                Style::default().fg(theme.muted).bg(theme.secondary),
            )),
        );
        cy = cy.saturating_add(2);
    }
    if cy < inner.bottom() {
        paint_centered(
            buf,
            inner,
            cy,
            &Line::from(Span::styled(
                "Shift+Tab agent · ^K palette · Alt+B rail · Alt+S sessions · F8 tab",
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            )),
        );
        cy = cy.saturating_add(2);
    }
    if recents_count > 0 && cy < inner.bottom() {
        paint_line(
            buf,
            inner.x.saturating_add(2),
            cy,
            inner.width.saturating_sub(4),
            &Line::from(Span::styled(
                "Recent conversations (click to open)",
                Style::default()
                    .fg(theme.primary)
                    .bg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            )),
        );
        cy = cy.saturating_add(1);
        for conv in state.known_conversations.iter().take(recents_count) {
            if cy >= inner.bottom() {
                break;
            }
            let short = conv.id.get(..8).unwrap_or(&conv.id);
            let active = state.conversation.conversation_id.as_deref() == Some(conv.id.as_str());
            let marker = if active { "▸ " } else { "· " };
            paint_line(
                buf,
                inner.x.saturating_add(2),
                cy,
                inner.width.saturating_sub(4),
                &Line::from(vec![
                    Span::styled(
                        marker,
                        Style::default().fg(theme.accent).bg(theme.secondary),
                    ),
                    Span::styled(
                        short.to_owned(),
                        Style::default()
                            .fg(if active {
                                theme.primary
                            } else {
                                theme.foreground
                            })
                            .bg(theme.secondary)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("  {}", conv.name),
                        Style::default().fg(theme.muted).bg(theme.secondary),
                    ),
                ]),
            );
            hits.rows.push(RowHit {
                row: cy,
                x_start: inner.x.saturating_add(2),
                x_end: inner.right().saturating_sub(2),
                target: ClickTarget::OpenConversation(conv.id.clone()),
            });
            cy = cy.saturating_add(1);
        }
    }
    true
}

fn paint_centered(buf: &mut Buffer, area: Rect, y: u16, line: &Line<'_>) {
    let w = line
        .spans
        .iter()
        .fold(0usize, |acc, s| acc.saturating_add(s.content.width()));
    let draw_w = u16::try_from(w).unwrap_or(u16::MAX).min(area.width);
    let x = area.x.saturating_add(area.width.saturating_sub(draw_w) / 2);
    paint_line(buf, x, y, draw_w, line);
}

fn format_compact_ctx(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{}M", tokens / 1_000_000)
    } else if tokens >= 1_000 {
        format!("{}k", tokens / 1_000)
    } else {
        tokens.to_string()
    }
}
