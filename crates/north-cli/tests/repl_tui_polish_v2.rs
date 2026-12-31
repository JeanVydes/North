//! Headless tests for TUI Polish v2: welcome hero, side rail, cursor editing,
//! bracketed paste, `@file` mentions, `Shift+Tab` agent cycle, sessions modal,
//! scroll-to-bottom pill, `+N -M` diff stats, and OSC 52 copy.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use north_cli::repl::command::{active_at_mention, suggest_workspace_files};
use north_cli::repl::config::ReplConfig;
use north_cli::repl::input::{ReplAction, handle_key, handle_mouse, handle_paste};
use north_cli::repl::precedence::{
    CatalogAgent, CatalogBinding, CatalogSnapshot, ReasoningCapsView, SessionAgentPolicyView,
};
use north_cli::repl::state::{
    ActiveOverlay, ConversationSummary, MessageVisibility, ReplState, ToolCardState,
    ToolCardStatus, TranscriptEntry, TranscriptRole,
};
use north_cli::repl::ui::{ClickTarget, render_state_interactive};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use std::path::Path;

fn agent(id: &str, name: &str) -> CatalogAgent {
    CatalogAgent {
        id: id.to_owned(),
        name: name.to_owned(),
        default_model: None,
        default_reasoning: None,
    }
}

fn sample_catalog() -> CatalogSnapshot {
    CatalogSnapshot {
        session_policy: SessionAgentPolicyView::WorkspaceAllAuthorized,
        default_agent: Some("coder".to_owned()),
        default_binding: Some("nemotron".to_owned()),
        agents: vec![
            agent("coder", "Coder"),
            agent("architect", "Architect"),
            agent("chat", "Chat"),
        ],
        bindings: vec![CatalogBinding {
            alias: "nemotron".to_owned(),
            provider: "openrouter".to_owned(),
            model: "nvidia/nemotron-3.5-super-vl:free".to_owned(),
            is_default: true,
            max_context: Some(1_000_000),
            input_modalities: vec!["text".to_owned()],
            modality_limits: Vec::new(),
            reasoning: ReasoningCapsView {
                supported: true,
                can_disable: true,
                efforts: vec!["low".to_owned(), "medium".to_owned(), "high".to_owned()],
                default_effort: Some("medium".to_owned()),
                supports_budget: false,
                max_budget: None,
            },
        }],
    }
}

fn buffer_text(buf: &Buffer, area: Rect) -> String {
    let mut out = String::new();
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            if let Some(cell) = buf.cell((x, y)) {
                out.push_str(cell.symbol());
            }
        }
        out.push('\n');
    }
    out
}

fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, mods)
}

#[test]
fn welcome_hero_renders_and_recent_conversation_is_clickable() {
    let mut state = ReplState::new(ReplConfig::default());
    state.catalog = Some(sample_catalog());
    state.known_conversations.push(ConversationSummary {
        id: "conv-abcdef12-3456".to_owned(),
        name: "refactor-auth".to_owned(),
    });
    let area = Rect::new(0, 0, 120, 36);
    let mut buf = Buffer::empty(area);
    render_state_interactive(&mut state, area, &mut buf);
    let screen = buffer_text(&buf, area);
    assert!(screen.contains("NORTH"), "hero title missing:\n{screen}");
    assert!(
        screen.contains("refactor-auth"),
        "recent conv missing:\n{screen}"
    );

    let (col, row) = state
        .hit_map
        .rows
        .iter()
        .find(|r| matches!(&r.target, ClickTarget::OpenConversation(id) if id == "conv-abcdef12-3456"))
        .map(|r| (r.x_start, r.row))
        .expect("recent conversation hit missing");
    let action = handle_mouse(
        &mut state,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        },
    );
    assert_eq!(
        action,
        ReplAction::OpenConversation("conv-abcdef12-3456".to_owned())
    );
}

#[test]
fn inspector_rail_responsive_toggle_and_modified_file_diff_stats() {
    let mut state = ReplState::new(ReplConfig::default());
    state.catalog = Some(sample_catalog());
    let mut card = ToolCardState::new("call-edit-1".to_owned(), "edit".to_owned());
    card.status = ToolCardStatus::Completed;
    card.summary = "src/main.rs".to_owned();
    card.old_text = Some("let a = 1;\nlet b = 2;".to_owned());
    card.new_text = Some("let a = 1;\nlet b = 3;\nlet c = 4;".to_owned());
    state.tool_order.push(card.call_id.clone());
    state.tools.insert(card.call_id.clone(), card);
    state.push_entry(TranscriptEntry {
        id: "t1".to_owned(),
        role: TranscriptRole::Tool,
        visibility: MessageVisibility::UserVisible,
        text: String::new(),
        reasoning: Vec::new(),
        tool_call_ids: vec!["call-edit-1".to_owned()],
    });

    let wide = Rect::new(0, 0, 120, 36);
    let mut buf_wide = Buffer::empty(wide);
    render_state_interactive(&mut state, wide, &mut buf_wide);
    let wide_text = buffer_text(&buf_wide, wide);
    assert!(
        wide_text.contains("Inspector"),
        "rail missing on wide screen"
    );
    assert!(
        wide_text.contains("+2"),
        "added count missing:\n{wide_text}"
    );
    assert!(
        wide_text.contains("-1"),
        "removed count missing:\n{wide_text}"
    );

    let narrow = Rect::new(0, 0, 80, 24);
    let mut buf_narrow = Buffer::empty(narrow);
    render_state_interactive(&mut state, narrow, &mut buf_narrow);
    let narrow_text = buffer_text(&buf_narrow, narrow);
    assert!(
        !narrow_text.contains("Inspector · Alt+B"),
        "rail should collapse on narrow screen"
    );

    let _ = handle_key(&mut state, key(KeyCode::Char('b'), KeyModifiers::ALT));
    assert!(!state.show_rail);
    let mut buf_hidden = Buffer::empty(wide);
    render_state_interactive(&mut state, wide, &mut buf_hidden);
    assert!(!buffer_text(&buf_hidden, wide).contains("Inspector · Alt+B"));
}

#[test]
fn composer_cursor_editing_utf8_and_bracketed_paste() {
    let mut state = ReplState::new(ReplConfig::default());
    let _ = handle_paste(&mut state, "hola mundo\r\nsegunda");
    assert_eq!(state.composer, "hola mundo\nsegunda");
    assert_eq!(state.composer_cursor, state.composer.len());

    let _ = handle_key(&mut state, key(KeyCode::Home, KeyModifiers::NONE));
    let _ = handle_key(&mut state, key(KeyCode::Char('á'), KeyModifiers::NONE));
    assert_eq!(state.composer, "hola mundo\násegunda");

    let _ = handle_key(&mut state, key(KeyCode::Left, KeyModifiers::NONE));
    let _ = handle_key(&mut state, key(KeyCode::Delete, KeyModifiers::NONE));
    assert_eq!(state.composer, "hola mundo\nsegunda");

    let _ = handle_key(&mut state, key(KeyCode::End, KeyModifiers::NONE));
    let _ = handle_key(&mut state, key(KeyCode::Char('w'), KeyModifiers::CONTROL));
    assert_eq!(state.composer, "hola mundo\n");

    let _ = handle_key(&mut state, key(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert_eq!(state.composer, "");
    assert_eq!(state.composer_cursor, 0);
}

#[test]
fn at_file_mention_detects_filters_and_inserts_without_submitting() {
    assert_eq!(active_at_mention("read @Car", 9), Some((5, "Car")));
    assert_eq!(active_at_mention("email a@b.com", 13), None);

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let hits = suggest_workspace_files("Cargo", root);
    assert!(hits.iter().any(|s| s.value == "@Cargo.toml"));

    let mut state = ReplState::new(ReplConfig::default());
    state.composer_set("check @Cargo".to_owned());
    state.suggestions = hits;
    state.selected_suggestion = state
        .suggestions
        .iter()
        .position(|s| s.value == "@Cargo.toml")
        .unwrap_or(0);
    let action = handle_key(&mut state, key(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(action, ReplAction::Redraw);
    assert_eq!(state.composer, "check @Cargo.toml ");
    assert_eq!(state.composer_cursor, state.composer.len());
    assert_eq!(state.suggestions.len(), 0);
}

#[test]
fn shift_tab_cycles_agents_and_alt_y_copies_latest_assistant_response() {
    let mut state = ReplState::new(ReplConfig::default());
    state.catalog = Some(sample_catalog());
    let _ = handle_key(&mut state, key(KeyCode::BackTab, KeyModifiers::SHIFT));
    assert_eq!(state.layers.agent_override.as_deref(), Some("architect"));
    let _ = handle_key(&mut state, key(KeyCode::BackTab, KeyModifiers::SHIFT));
    assert_eq!(state.layers.agent_override.as_deref(), Some("chat"));
    let _ = handle_key(&mut state, key(KeyCode::BackTab, KeyModifiers::SHIFT));
    assert_eq!(state.layers.agent_override.as_deref(), Some("coder"));

    state.push_entry(TranscriptEntry {
        id: "a1".to_owned(),
        role: TranscriptRole::Assistant,
        visibility: MessageVisibility::UserVisible,
        text: "Final answer payload".to_owned(),
        reasoning: Vec::new(),
        tool_call_ids: Vec::new(),
    });
    let action = handle_key(&mut state, key(KeyCode::Char('y'), KeyModifiers::ALT));
    assert_eq!(
        action,
        ReplAction::CopyText("Final answer payload".to_owned())
    );
}

#[test]
fn sessions_modal_filters_and_scroll_pill_resets_scroll() {
    let mut state = ReplState::new(ReplConfig::default());
    state.known_conversations = vec![
        ConversationSummary {
            id: "conv-11111111".to_owned(),
            name: "alpha".to_owned(),
        },
        ConversationSummary {
            id: "conv-22222222".to_owned(),
            name: "beta-api".to_owned(),
        },
    ];
    let _ = handle_key(&mut state, key(KeyCode::Char('s'), KeyModifiers::ALT));
    assert!(matches!(state.overlay, ActiveOverlay::Sessions { .. }));
    let _ = handle_key(&mut state, key(KeyCode::Char('b'), KeyModifiers::NONE));
    let _ = handle_key(&mut state, key(KeyCode::Char('e'), KeyModifiers::NONE));
    let action = handle_key(&mut state, key(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        action,
        ReplAction::OpenConversation("conv-22222222".to_owned())
    );
    assert!(matches!(state.overlay, ActiveOverlay::None));
    for i in 0..40 {
        state.push_entry(TranscriptEntry {
            id: format!("u-{i}"),
            role: TranscriptRole::User,
            visibility: MessageVisibility::UserVisible,
            text: format!("message line {i}"),
            reasoning: Vec::new(),
            tool_call_ids: Vec::new(),
        });
    }
    state.scroll_from_bottom = 12;
    let area = Rect::new(0, 0, 100, 24);
    let mut buf = Buffer::empty(area);
    render_state_interactive(&mut state, area, &mut buf);
    assert!(buffer_text(&buf, area).contains("latest"));
    let (pcol, prow) = state
        .hit_map
        .rows
        .iter()
        .find(|r| r.target == ClickTarget::ScrollBottom)
        .map(|r| (r.x_start, r.row))
        .expect("scroll-to-bottom pill hit missing");
    let reset = handle_mouse(
        &mut state,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: pcol,
            row: prow,
            modifiers: KeyModifiers::NONE,
        },
    );
    assert_eq!(reset, ReplAction::Redraw);
    assert_eq!(state.scroll_from_bottom, 0);
}
