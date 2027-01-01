//! Headless `ratatui::buffer::Buffer` render & keybind tests for the polished North REPL.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use north_cli::repl::config::ReplConfig;
use north_cli::repl::input::{ReplAction, handle_key};
use north_cli::repl::state::{
    ActiveExecutionState, ActiveOverlay, BudgetConfidenceView, JobLifecycle, JobStatus, JobSummary,
    MessageVisibility, ReplState, SessionStatus, ToolCardState, ToolCardStatus, TranscriptEntry,
    TranscriptRole,
};
use north_cli::repl::ui::render_state;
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

fn populated_state() -> ReplState {
    let mut state = ReplState::new(ReplConfig::default());
    state.conversation.status = SessionStatus::Connected;
    state.conversation.session_id = Some("sess-1234567890".to_owned());
    state.conversation.conversation_id = Some("conv-4567890123".to_owned());
    state.push_entry(TranscriptEntry {
        id: "u1".to_owned(),
        role: TranscriptRole::User,
        visibility: MessageVisibility::UserVisible,
        text: "inspect **workspace** with `read`".to_owned(),
        reasoning: Vec::new(),
        tool_call_ids: Vec::new(),
    });
    state.push_entry(TranscriptEntry {
        id: "a1".to_owned(),
        role: TranscriptRole::Assistant,
        visibility: MessageVisibility::UserVisible,
        text: "# Summary\n\n- **ok** item\n\n```rust\nfn main() {}\n```\n\n| K | V |\n| - | - |\n| a | 1 |".to_owned(),
        reasoning: Vec::new(),
        tool_call_ids: Vec::new(),
    });
    state.push_entry(TranscriptEntry {
        id: "internal-hidden".to_owned(),
        role: TranscriptRole::Extension,
        visibility: MessageVisibility::Internal,
        text: "HIDDEN_SENTINEL".to_owned(),
        reasoning: Vec::new(),
        tool_call_ids: Vec::new(),
    });
    let mut exec = ActiveExecutionState::new("exec-9".to_owned());
    exec.push_reasoning_delta(0, "## Plan\n\nCheck **REASONING_BODY_TEXT**");
    exec.push_text_delta("streaming **reply**");
    state.execution = Some(exec);

    let call_id = north_domain::CallId::new();
    let mut card = ToolCardState::new(call_id.to_string(), "shell".to_owned());
    "cargo test".clone_into(&mut card.summary);
    card.status = ToolCardStatus::Completed;
    card.duration_ms = Some(150);
    card.push_output(false, "test result: ok\n".to_owned());
    state.tools.insert(call_id.to_string(), card);

    state.jobs.push(JobSummary {
        id: north_domain::jobs::JobId::generate(),
        execution_id: None,
        call_id: Some(call_id),
        label: "tail -f app.log".to_owned(),
        lifecycle: JobLifecycle::Background,
        status: JobStatus::Running,
        outcome: None,
        elapsed_ms: 42,
        output_bytes: 128,
        output_truncated: false,
        interactive: true,
    });
    state.budget.apply(
        4_000,
        Some(16_000),
        Some(12_000),
        Some(25),
        BudgetConfidenceView::Exact,
        "usage".to_owned(),
    );
    state
}

#[test]
fn renders_all_themes_and_terminal_sizes_without_panicking() {
    let mut state = populated_state();
    for theme in ["dark", "light", "bone", "amoled"] {
        state.config.ui.theme = theme.to_owned();
        for (w, h) in [(140, 40), (80, 24), (60, 20), (24, 8), (20, 6)] {
            let area = Rect::new(0, 0, w, h);
            let mut buf = Buffer::empty(area);
            render_state(&state, area, &mut buf);
        }
    }
}

#[test]
fn transcript_markdown_boxes_collapsible_thinking_and_compact_footer() {
    let mut state = populated_state();
    let area = Rect::new(0, 0, 120, 42);

    let mut collapsed_buf = Buffer::empty(area);
    render_state(&state, area, &mut collapsed_buf);
    let collapsed = buffer_text(&collapsed_buf);
    assert!(collapsed.contains("North REPL"));
    assert!(collapsed.contains("workspace"));
    assert!(!collapsed.contains("**workspace**"));
    assert!(collapsed.contains("Summary"));
    assert!(collapsed.contains("─ rust ─"));
    assert!(collapsed.contains("fn main() {}"));
    assert!(!collapsed.contains("HIDDEN_SENTINEL"));
    // Footer sits on the very last row with compact inline gauge (not full-width).
    let last_row = collapsed.lines().last().unwrap_or("");
    assert!(last_row.contains("ctx 4000/16000 (exact)"));
    assert!(last_row.contains("Alt+Q quit"));
    assert!(last_row.contains("^K cmds"));
    assert!(last_row.contains("^R think"));
    assert!(last_row.contains("^E tool"));
    assert!(last_row.contains("^D diff"));
    assert!(last_row.contains("[██░░░░░░] 25%"));

    // Toggle thinking expanded via Zellij-safe Ctrl+R -> Markdown rendered inside rounded box.
    let ctrl_r = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(handle_key(&mut state, ctrl_r), ReplAction::Redraw);
    let mut expanded_buf = Buffer::empty(area);
    render_state(&state, area, &mut expanded_buf);
    let expanded = buffer_text(&expanded_buf);
    assert!(expanded.contains("REASONING_BODY_TEXT"));
    assert!(!expanded.contains("**REASONING_BODY_TEXT**"));
    assert!(expanded.contains("╭─"));
    assert!(expanded.contains("╰"));
}

#[test]
fn autocomplete_popup_and_extensible_keybinds_work() {
    let mut state = ReplState::new(ReplConfig::default());
    state.conversation.status = SessionStatus::Connected;

    // Typing "/" immediately populates suggestions and renders popup box.
    assert_eq!(
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE)
        ),
        ReplAction::Redraw
    );
    assert_ne!(
        state.suggestions,
        [] as [north_cli::repl::command::Suggestion; 0]
    );
    let area = Rect::new(0, 0, 100, 30);
    let mut buf = Buffer::empty(area);
    render_state(&state, area, &mut buf);
    let text = buffer_text(&buf);
    assert!(text.contains("slash commands"));
    assert!(text.contains("/session"));
    assert!(text.contains("Tab complete"));

    // Alt+Q (Zellij-safe primary) and Ctrl+Q (alias) both exit immediately.
    assert_eq!(
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::ALT)
        ),
        ReplAction::Exit
    );
    assert_eq!(
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL)
        ),
        ReplAction::Exit
    );

    // Alt+M cycles delivery mode (steer -> queue -> interrupt -> steer) and shows in footer.
    assert_eq!(
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT)
        ),
        ReplAction::Redraw
    );
    assert_eq!(state.config.session.delivery.as_str(), "queue");
    let mut mode_buf = Buffer::empty(area);
    render_state(&state, area, &mut mode_buf);
    assert!(buffer_text(&mode_buf).contains("mode:queue"));

    // First Esc closes popup keeping "/"; second Esc clears composer.
    let _ = handle_key(&mut state, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(
        state.suggestions,
        [] as [north_cli::repl::command::Suggestion; 0]
    );
    assert_eq!(state.composer, "/");
    let _ = handle_key(&mut state, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(state.composer, "");
    let _ = handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
    );
    let _ = handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
    );
    let _ = handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE),
    );
    assert_eq!(state.composer, "a\nb");

    // Smart Ctrl+C clears non-empty composer, then warns, then double-press quits.
    assert_eq!(
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
        ),
        ReplAction::Redraw
    );
    assert_eq!(state.composer, "");
    assert_eq!(
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
        ),
        ReplAction::Redraw
    );
    assert!(state.toast.is_some());
    assert_eq!(
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
        ),
        ReplAction::Exit
    );
}

#[test]
fn renders_overlays_and_reduced_motion_cleanly() {
    let mut state = populated_state();
    state.config.ui.reduced_motion = true;
    state.set_toast("send failed: backend rejected request with long explanatory detail");
    let area = Rect::new(0, 0, 100, 32);

    for overlay in [
        ActiveOverlay::Palette {
            query: "mod".to_owned(),
            selected: 0,
        },
        ActiveOverlay::Help,
        ActiveOverlay::Diff {
            title: "src/lib.rs".to_owned(),
            old_text: "old line\n".to_owned(),
            new_text: "new line\n".to_owned(),
            split: false,
        },
        ActiveOverlay::Notice {
            title: "Session Denied".to_owned(),
            message: "forbidden".to_owned(),
        },
    ] {
        state.overlay = overlay;
        let mut buf = Buffer::empty(area);
        render_state(&state, area, &mut buf);
    }
}
