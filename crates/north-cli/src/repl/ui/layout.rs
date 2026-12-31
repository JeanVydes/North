//! Exact-constraint vertical layout renderer (Header | Transcript | Composer | Footer).

use super::hit::UiHitMap;
use super::paint::{fill_rect, paint_line, spinner_frame};
use super::{composer, footer, overlays, rail, tabs, transcript_view};
use crate::repl::config::{ThemeName, resolve_theme};
use crate::repl::state::{ReplState, SessionStatus};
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
    let mut hits = UiHitMap::default();
    render_into(state, area, buf, &mut hits);
}

/// Renders [`ReplState`] into `buf` and updates `state.hit_map` for mouse & cursor handling.
pub fn render_state_interactive(state: &mut ReplState, area: Rect, buf: &mut Buffer) {
    let mut hits = UiHitMap::default();
    render_into(state, area, buf, &mut hits);
    state.hit_map = hits;
}

fn render_into(state: &ReplState, area: Rect, buf: &mut Buffer, hits: &mut UiHitMap) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let theme = resolve_theme(&state.config.ui, &state.config.ui.theme)
        .unwrap_or_else(|_| ThemeName::Dark.palette());
    fill_rect(buf, area, theme.background);

    let comp_h = composer::composer_height(state, area.width).min(area.height.saturating_sub(2));
    let (header_area, tab_area, transcript_area, composer_area, footer_area) =
        if state.tabs.is_empty() {
            let chunks = Layout::vertical([
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(comp_h),
                Constraint::Length(1),
            ])
            .split(area);
            let (Some(&h), Some(&tr), Some(&c), Some(&f)) =
                (chunks.first(), chunks.get(1), chunks.get(2), chunks.get(3))
            else {
                return;
            };
            (h, None, tr, c, f)
        } else {
            let chunks = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(comp_h),
                Constraint::Length(1),
            ])
            .split(area);
            let (Some(&h), Some(&tb), Some(&tr), Some(&c), Some(&f)) = (
                chunks.first(),
                chunks.get(1),
                chunks.get(2),
                chunks.get(3),
                chunks.get(4),
            ) else {
                return;
            };
            (h, Some(tb), tr, c, f)
        };

    let (main_transcript, rail_area) = if state.show_rail && transcript_area.width >= 100 {
        let cols =
            Layout::horizontal([Constraint::Min(1), Constraint::Length(30)]).split(transcript_area);
        (
            cols.first().copied().unwrap_or(transcript_area),
            cols.get(1).copied(),
        )
    } else {
        (transcript_area, None)
    };
    hits.transcript_rect = main_transcript;
    hits.composer_rect = composer_area;

    render_header(state, header_area, buf, &theme);
    if let Some(tb) = tab_area {
        tabs::render_tabs(state, tb, buf, &theme, hits);
    }
    transcript_view::render_transcript(state, main_transcript, buf, &theme, hits);
    if let Some(ra) = rail_area {
        rail::render_rail(state, ra, buf, &theme, hits);
    }
    hits.cursor_pos = composer::render_composer(state, composer_area, buf, &theme);
    hits.footer_mode_rect = footer::render_footer(state, footer_area, buf, &theme);
    composer::render_autocomplete(state, composer_area, buf, &theme, hits);
    overlays::render_toast(state, main_transcript, composer_area, buf, &theme);
    hits.overlay_rect = overlays::render_overlay(state, area, buf, &theme, hits);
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
