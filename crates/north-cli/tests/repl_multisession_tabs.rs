//! Tests for multi-session tabs, concurrent background streaming, live unread
//! markers, tab bar mouse/key actions, scoped shell job display, retry failure
//! diagnostics, and full persisted `/session` suggestions.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use north_cli::repl::client::{ObservePageWire, apply_observe_page};
use north_cli::repl::command::suggest_arguments_with_conversations;
use north_cli::repl::config::{ReplConfig, UiConfig};
use north_cli::repl::input::{ReplAction, handle_key, handle_mouse};
use north_cli::repl::state::{
    ActiveExecutionState, ConversationSummary, JobLifecycle, JobOutcome, JobStatus, JobSummary,
    MessageVisibility, ReplState, SessionStatus, TranscriptEntry, TranscriptRole,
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
#[allow(
    clippy::too_many_lines,
    reason = "end-to-end multi-tab isolation, background streaming, mouse clicks, and shortcuts"
)]
fn multisession_tabs_preserve_history_drafts_and_background_streams()
-> Result<(), Box<dyn std::error::Error>> {
    let mut state = ReplState::new(ReplConfig::default());
    state.conversation.status = SessionStatus::Connected;
    state.register_initial_tab("conv-alpha".to_owned(), "alpha".to_owned());
    state.push_entry(TranscriptEntry {
        id: "u1".to_owned(),
        role: TranscriptRole::User,
        visibility: MessageVisibility::UserVisible,
        text: "ALPHA_HISTORY".to_owned(),
        reasoning: Vec::new(),
        tool_call_ids: Vec::new(),
    });
    state.composer_set("draft-alpha".to_owned());
    state.execution = Some(ActiveExecutionState::new("exec-alpha".to_owned()));

    // Open a second tab; alpha's history, draft, and execution stay intact.
    let (tab2, created) = state.open_or_focus_tab("conv-beta".to_owned(), "beta".to_owned(), None);
    assert!(created);
    assert_eq!(tab2, 1);
    assert_eq!(state.transcript, [] as [TranscriptEntry; 0]);
    assert_eq!(state.composer, "");
    assert!(state.execution.is_none());
    state.composer_set("draft-beta".to_owned());
    assert!(state.any_tab_streaming());

    // Simulate background polling on tab 0 while tab 1 remains focused.
    state.swap_active_with_tab(0);
    let page: ObservePageWire = serde_json::from_str(
        r#"{"execution":"exec-alpha","termination":null,"next_cursor":1,"events":[{"cursor":1,"event":"provisional-text-delta","text":"BG_STREAM_CHUNK"}]}"#,
    )?;
    let _ = apply_observe_page(&mut state, page);
    state.swap_active_with_tab(1);
    state.mark_tab_unread(0);
    assert_eq!(state.composer, "draft-beta");
    assert!(state.tabs[0].unread);

    let area = Rect::new(0, 0, 120, 32);
    let mut buf = Buffer::empty(area);
    render_state_interactive(&mut state, area, &mut buf);
    let rendered = buffer_text(&buf);
    assert!(rendered.contains("1:alpha"));
    assert!(rendered.contains("2:beta"));
    assert!(rendered.contains("◆"));
    assert!(!rendered.contains("ALPHA_HISTORY"));

    // Clicking tab 1 emits SwitchTab(0), clears unread, and restores alpha.
    let hit = state
        .hit_map
        .rows
        .iter()
        .find(|h| h.target == ClickTarget::FocusTab(0))
        .cloned()
        .ok_or("missing FocusTab(0) hit")?;
    assert_eq!(
        handle_mouse(
            &mut state,
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: hit.x_start,
                row: hit.row,
                modifiers: KeyModifiers::NONE,
            }
        ),
        ReplAction::SwitchTab(0)
    );
    assert!(state.switch_to_tab(0));
    assert!(!state.tabs[0].unread);
    assert_eq!(state.composer, "draft-alpha");
    assert_eq!(state.transcript[0].text, "ALPHA_HISTORY");
    assert_eq!(
        state.execution.as_ref().map(|e| e.text.as_str()),
        Some("BG_STREAM_CHUNK")
    );

    // Click close button on tab 1 emits CloseTab(1), click [+] emits NewTab.
    let mut buf2 = Buffer::empty(area);
    render_state_interactive(&mut state, area, &mut buf2);
    let close_hit = state
        .hit_map
        .rows
        .iter()
        .find(|h| h.target == ClickTarget::CloseTab(1))
        .cloned()
        .ok_or("missing CloseTab(1) hit")?;
    assert_eq!(
        handle_mouse(
            &mut state,
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: close_hit.x_start,
                row: close_hit.row,
                modifiers: KeyModifiers::NONE,
            }
        ),
        ReplAction::CloseTab(1)
    );
    let plus_hit = state
        .hit_map
        .rows
        .iter()
        .find(|h| h.target == ClickTarget::NewTab)
        .cloned()
        .ok_or("missing NewTab hit")?;
    assert_eq!(
        handle_mouse(
            &mut state,
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: plus_hit.x_start,
                row: plus_hit.row,
                modifiers: KeyModifiers::NONE,
            }
        ),
        ReplAction::NewTab
    );

    // Zellij-safe tab shortcuts work.
    assert_eq!(
        handle_key(&mut state, KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE)),
        ReplAction::NewTab
    );
    assert_eq!(
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('2'), KeyModifiers::ALT)
        ),
        ReplAction::SwitchTab(1)
    );
    Ok(())
}

#[test]
fn jobs_are_scoped_to_active_tab_and_active_status() {
    let mut state = ReplState::new(ReplConfig::default());
    state.conversation.status = SessionStatus::Connected;
    let owned_call = north_domain::CallId::new();
    let foreign_call = north_domain::CallId::new();
    let _ = state.ensure_tool_card(owned_call.to_string(), "shell".to_owned());
    let live_id = north_domain::jobs::JobId::generate();
    let other_id = north_domain::jobs::JobId::generate();
    let done_id = north_domain::jobs::JobId::generate();
    state.jobs = vec![
        JobSummary {
            id: live_id,
            execution_id: None,
            call_id: Some(owned_call),
            label: "sleep 10".to_owned(),
            lifecycle: JobLifecycle::Background,
            status: JobStatus::Running,
            outcome: None,
            elapsed_ms: 10,
            output_bytes: 0,
            output_truncated: false,
            interactive: false,
        },
        JobSummary {
            id: other_id,
            execution_id: None,
            call_id: Some(foreign_call),
            label: "echo hi".to_owned(),
            lifecycle: JobLifecycle::Background,
            status: JobStatus::Running,
            outcome: None,
            elapsed_ms: 10,
            output_bytes: 0,
            output_truncated: false,
            interactive: false,
        },
        JobSummary {
            id: done_id,
            execution_id: None,
            call_id: Some(owned_call),
            label: "ls".to_owned(),
            lifecycle: JobLifecycle::Background,
            status: JobStatus::Finished,
            outcome: Some(JobOutcome::Succeeded),
            elapsed_ms: 5,
            output_bytes: 12,
            output_truncated: false,
            interactive: false,
        },
    ];
    let area = Rect::new(0, 0, 120, 24);
    let mut buf = Buffer::empty(area);
    render_state_interactive(&mut state, area, &mut buf);
    let text = buffer_text(&buf);
    assert!(text.contains(&live_id.to_string()));
    assert!(!text.contains(&other_id.to_string()));
    assert!(!text.contains(&done_id.to_string()));
}

#[test]
fn retry_reason_surfaces_on_failed_termination_and_session_lists_all_convs()
-> Result<(), Box<dyn std::error::Error>> {
    let mut state = ReplState::new(ReplConfig::default());
    let page: ObservePageWire = serde_json::from_str(
        r#"{
            "execution": "exec-fail",
            "termination": "failed",
            "next_cursor": 2,
            "events": [
                {"cursor": 1, "event": "retry-scheduled", "retry_attempt": 1, "delay_ms": 500, "reason": "rate_limited"},
                {"cursor": 2, "event": "terminal", "outcome": {"execution": "exec-fail", "termination": "failed"}}
            ]
        }"#,
    )?;
    let _ = apply_observe_page(&mut state, page);
    assert!(
        state
            .toast
            .as_deref()
            .is_some_and(|t| t.contains("failed") && t.contains("rate_limited"))
    );
    assert!(
        state
            .transcript
            .iter()
            .any(|e| e.role == TranscriptRole::System && e.text.contains("rate_limited"))
    );

    let convs = vec![
        ConversationSummary {
            id: "01a2-first".to_owned(),
            name: "alpha".to_owned(),
        },
        ConversationSummary {
            id: "01a2-second".to_owned(),
            name: "beta".to_owned(),
        },
    ];
    let sugs = suggest_arguments_with_conversations(
        "/session ",
        None,
        None,
        &UiConfig::default(),
        &convs,
        &["01a2-first".to_owned()],
    );
    assert_eq!(sugs.len(), 3);
    assert_eq!(sugs[0].value, "/session new");
    assert_eq!(sugs[1].value, "/session 01a2-first");
    assert!(sugs[1].detail.contains("(open)"));
    assert_eq!(sugs[2].value, "/session 01a2-second");
    assert!(!sugs[2].detail.contains("(open)"));
    Ok(())
}
