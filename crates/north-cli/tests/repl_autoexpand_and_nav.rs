//! Tests for auto-expand toggles on tools/thinking and wrapping/clicking in
//! slash autocomplete and Command Palette.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use north_cli::repl::config::ReplConfig;
use north_cli::repl::input::{ReplAction, handle_key, handle_mouse};
use north_cli::repl::state::{ActiveOverlay, ReplState, SessionStatus};
use north_cli::repl::ui::{ClickTarget, render_state_interactive};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

#[test]
fn ctrl_e_and_ctrl_o_expand_existing_and_newly_arriving_tools() {
    let mut state = ReplState::new(ReplConfig::default());
    let first = state.ensure_tool_card("t1".to_owned(), "read".to_owned());
    assert!(!first.expanded);

    // Ctrl+O toggles auto-expand ON: existing card expands AND future cards start expanded.
    assert_eq!(
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL)
        ),
        ReplAction::Redraw
    );
    assert!(state.tools_expanded_default);
    assert!(state.tools.get("t1").is_some_and(|c| c.expanded));

    let second = state.ensure_tool_card("t2".to_owned(), "shell".to_owned());
    assert!(second.expanded);

    // Ctrl+E toggles auto-expand OFF: all cards collapse and future cards start collapsed.
    assert_eq!(
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL)
        ),
        ReplAction::Redraw
    );
    assert!(!state.tools_expanded_default);
    assert!(state.tools.values().all(|c| !c.expanded));
    let third = state.ensure_tool_card("t3".to_owned(), "edit".to_owned());
    assert!(!third.expanded);
}

#[test]
fn autocomplete_and_palette_support_arrow_wrap_wheel_and_click()
-> Result<(), Box<dyn std::error::Error>> {
    let mut state = ReplState::new(ReplConfig::default());
    state.conversation.status = SessionStatus::Connected;
    let _ = handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
    );
    let total = state.suggestions.len();
    assert!(total > 2);

    // Up from index 0 wraps to last item; Down wraps back to 0.
    let _ = handle_key(&mut state, KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(state.selected_suggestion, total - 1);
    let _ = handle_key(&mut state, KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(state.selected_suggestion, 0);

    let area = Rect::new(0, 0, 120, 32);
    let mut buf = Buffer::empty(area);
    render_state_interactive(&mut state, area, &mut buf);

    // Wheel down over popup moves selection.
    let ac = state
        .hit_map
        .autocomplete_rect
        .ok_or("missing autocomplete_rect")?;
    let _ = handle_mouse(
        &mut state,
        MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: ac.x.saturating_add(2),
            row: ac.y.saturating_add(2),
            modifiers: KeyModifiers::NONE,
        },
    );
    assert_eq!(state.selected_suggestion, 1);

    // Click suggestion "/model" inserts "/model " and opens arg suggestions.
    let model_idx = state
        .suggestions
        .iter()
        .position(|s| s.value == "/model")
        .ok_or("missing /model suggestion")?;
    let model_hit = state
        .hit_map
        .rows
        .iter()
        .find(|h| h.target == ClickTarget::SelectSuggestion(model_idx))
        .cloned()
        .ok_or("missing click hit for /model")?;
    let _ = handle_mouse(
        &mut state,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: model_hit.x_start.saturating_add(1),
            row: model_hit.row,
            modifiers: KeyModifiers::NONE,
        },
    );
    assert_eq!(state.composer, "/model ");

    // Open Command Palette (Ctrl+K) and click a row to execute/insert it.
    let _ = handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL),
    );
    assert!(matches!(state.overlay, ActiveOverlay::Palette { .. }));
    let mut pbuf = Buffer::empty(area);
    render_state_interactive(&mut state, area, &mut pbuf);
    let pal_hit = state
        .hit_map
        .rows
        .iter()
        .find(|h| matches!(h.target, ClickTarget::SelectPaletteItem(_)))
        .cloned()
        .ok_or("missing palette row hit")?;
    let act = handle_mouse(
        &mut state,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: pal_hit.x_start.saturating_add(1),
            row: pal_hit.row,
            modifiers: KeyModifiers::NONE,
        },
    );
    assert!(matches!(state.overlay, ActiveOverlay::None));
    assert!(matches!(act, ReplAction::Redraw | ReplAction::Submit(_)));
    Ok(())
}
