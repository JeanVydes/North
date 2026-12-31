//! Tests for chronological timeline ordering, Zellij-safe keybinds,
//! mouse hit-testing (expandables, `[diff ^D]`, composer focus), split diffs,
//! and catalog-seeded context gauge formatting.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use north_cli::repl::client::{ObservePageWire, apply_observe_page};
use north_cli::repl::config::ReplConfig;
use north_cli::repl::input::{ReplAction, handle_key, handle_mouse};
use north_cli::repl::state::{
    ActiveOverlay, BudgetConfidenceView, ReplState, SessionStatus, ToolCardStatus,
};
use north_cli::repl::ui::{ClickTarget, render_state_interactive};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

fn buffer_text(buf: &Buffer) -> String {
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            if let Some(cell) = buf.cell((x, y)) {
                out.push_str(cell.symbol());
            }
        }
        out.push('\n');
    }
    out
}

#[test]
fn chronological_timeline_preserves_out_of_order_tool_uuids_and_inline_position()
-> Result<(), Box<dyn std::error::Error>> {
    let mut state = ReplState::new(ReplConfig::default());
    state.conversation.status = SessionStatus::Connected;

    // Note: "z-first" sorts AFTER "a-second" alphabetically, yet ran FIRST.
    let page_raw = r#"{
        "execution": "exec-chrono",
        "termination": "completed",
        "next_cursor": 6,
        "events": [
            {"cursor": 1, "event": "provisional-text-delta", "text": "STEP_ONE"},
            {"cursor": 2, "event": "tool-started", "call_id": "z-first", "name": "write"},
            {"cursor": 3, "event": "tool-settled", "call_id": "z-first", "status": "completed", "duration_ms": 12},
            {"cursor": 4, "event": "provisional-text-delta", "text": "STEP_TWO"},
            {"cursor": 5, "event": "tool-started", "call_id": "a-second", "name": "edit"},
            {"cursor": 6, "event": "tool-settled", "call_id": "a-second", "status": "completed", "duration_ms": 8}
        ]
    }"#;
    let page: ObservePageWire = serde_json::from_str(page_raw)?;
    assert!(apply_observe_page(&mut state, page));

    let area = Rect::new(0, 0, 120, 40);
    let mut buf = Buffer::empty(area);
    render_state_interactive(&mut state, area, &mut buf);
    let text = buffer_text(&buf);

    let p1 = text.find("STEP_ONE").ok_or("missing STEP_ONE")?;
    let p_write = text.find("write").ok_or("missing write")?;
    let p2 = text.find("STEP_TWO").ok_or("missing STEP_TWO")?;
    let p_edit = text.find("edit").ok_or("missing edit")?;
    assert!(
        p1 < p_write && p_write < p2 && p2 < p_edit,
        "expected chronological order: {p1} < {p_write} < {p2} < {p_edit}"
    );
    Ok(())
}

#[test]
fn mouse_clicks_toggle_tool_open_diff_dismiss_overlay_and_wheel_scrolls()
-> Result<(), Box<dyn std::error::Error>> {
    let mut state = ReplState::new(ReplConfig::default());
    state.conversation.status = SessionStatus::Connected;
    let card = state.ensure_tool_card("c-edit".to_owned(), "edit".to_owned());
    "src/lib.rs".clone_into(&mut card.summary);
    card.status = ToolCardStatus::Completed;
    card.old_text = Some("let x = 1;".to_owned());
    card.new_text = Some("let x = 2;".to_owned());

    let area = Rect::new(0, 0, 120, 32);
    let mut buf = Buffer::empty(area);
    render_state_interactive(&mut state, area, &mut buf);

    // Clicking the card header toggles expand/collapse with inline diff preview.
    let toggle_hit = state
        .hit_map
        .rows
        .iter()
        .find(|h| matches!(&h.target, ClickTarget::ToggleTool(id) if id == "c-edit"))
        .cloned()
        .ok_or("missing ToggleTool hit")?;
    assert_eq!(
        handle_mouse(
            &mut state,
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: toggle_hit.x_start,
                row: toggle_hit.row,
                modifiers: KeyModifiers::NONE,
            }
        ),
        ReplAction::Redraw
    );
    assert!(state.tools.get("c-edit").is_some_and(|c| c.expanded));
    let mut exp_buf = Buffer::empty(area);
    render_state_interactive(&mut state, area, &mut exp_buf);
    let exp_text = buffer_text(&exp_buf);
    assert!(exp_text.contains("- let x = 1;"));
    assert!(exp_text.contains("+ let x = 2;"));

    // Clicking [diff ^D] badge opens the full Diff overlay; pressing 's' toggles split mode.
    let diff_hit = state
        .hit_map
        .rows
        .iter()
        .find(|h| matches!(&h.target, ClickTarget::OpenToolDiff(id) if id == "c-edit"))
        .cloned()
        .ok_or("missing OpenToolDiff hit")?;
    let _ = handle_mouse(
        &mut state,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: diff_hit.x_start,
            row: diff_hit.row,
            modifiers: KeyModifiers::NONE,
        },
    );
    assert!(matches!(state.overlay, ActiveOverlay::Diff { .. }));
    let _ = handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
    );
    let mut split_buf = Buffer::empty(area);
    render_state_interactive(&mut state, area, &mut split_buf);
    assert!(buffer_text(&split_buf).contains("(split)"));

    // Pressing Tab dismisses overlay and restores focus to composer.
    let _ = handle_key(&mut state, KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert!(matches!(state.overlay, ActiveOverlay::None));

    // Re-open with Zellij-safe Ctrl+D, then click composer area to dismiss.
    let _ = handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
    );
    assert!(matches!(state.overlay, ActiveOverlay::Diff { .. }));
    let comp = state.hit_map.composer_rect;
    let _ = handle_mouse(
        &mut state,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: comp.x.saturating_add(1),
            row: comp.y.saturating_add(1),
            modifiers: KeyModifiers::NONE,
        },
    );
    assert!(matches!(state.overlay, ActiveOverlay::None));

    // Mouse wheel scrolls transcript.
    let _ = handle_mouse(
        &mut state,
        MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 5,
            row: 5,
            modifiers: KeyModifiers::NONE,
        },
    );
    assert_eq!(state.scroll_from_bottom, 3);
    Ok(())
}

#[test]
fn context_gauge_seeds_from_catalog_and_formats_million_token_limit() {
    let mut state = ReplState::new(ReplConfig::default());
    state.conversation.status = SessionStatus::Connected;
    state.budget.seed_limit(1_000_000);
    assert_eq!(state.budget.confidence, BudgetConfidenceView::Estimated);
    let area = Rect::new(0, 0, 120, 24);
    let mut buf = Buffer::empty(area);
    render_state_interactive(&mut state, area, &mut buf);
    let text = buffer_text(&buf);
    let last_row = text.lines().last().unwrap_or("");
    assert!(
        last_row.contains("ctx 0/1M (est)"),
        "unexpected footer: {last_row}"
    );
}
