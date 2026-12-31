//! Regression tests for North #107 audit fixes A1–A16 and reasoning visibility.

use north_cli::repl::client::{ObservePageWire, apply_observe_page};
use north_cli::repl::command::{SlashCommand, parse_slash_command, suggest_arguments};
use north_cli::repl::config::{ReplConfig, UiConfig};
use north_cli::repl::precedence::{
    CatalogAgent, CatalogBinding, CatalogSnapshot, EffortSpec, ModelSelector, ReasoningCapsView,
    SessionAgentPolicyView,
};
use north_cli::repl::state::{
    ActiveExecutionState, AttachmentItem, AttachmentSource, AttachmentStage, ExecutionPhaseView,
    MAX_ATTACHMENT_BYTES, MessageVisibility, ReasoningBlock, ReplState, TranscriptEntry,
    TranscriptRole,
};
use north_cli::repl::ui::render_state;
use std::collections::BTreeSet;
use std::path::PathBuf;

fn sample_catalog(policy: SessionAgentPolicyView) -> CatalogSnapshot {
    CatalogSnapshot {
        session_policy: policy,
        default_agent: Some("coder".to_owned()),
        default_binding: Some("fast".to_owned()),
        agents: vec![
            CatalogAgent {
                id: "coder".to_owned(),
                name: "Coder".to_owned(),
                default_model: None,
                default_reasoning: None,
            },
            CatalogAgent {
                id: "restricted".to_owned(),
                name: "Restricted".to_owned(),
                default_model: None,
                default_reasoning: None,
            },
        ],
        bindings: vec![CatalogBinding {
            alias: "fast".to_owned(),
            provider: "p".to_owned(),
            model: "m".to_owned(),
            is_default: true,
            max_context: Some(64_000),
            input_modalities: vec!["text".to_owned(), "image".to_owned()],
            modality_limits: Vec::new(),
            reasoning: ReasoningCapsView {
                supported: true,
                can_disable: true,
                efforts: vec!["low".to_owned(), "high".to_owned()],
                default_effort: Some("low".to_owned()),
                supports_budget: false,
                max_budget: None,
            },
        }],
    }
}

#[test]
fn effort_parse_strips_prefix_and_handles_none() {
    assert_eq!(
        EffortSpec::parse("effort:high"),
        Some(EffortSpec::Effort("high".to_owned()))
    );
    assert_eq!(EffortSpec::parse("effort:none"), Some(EffortSpec::Off));
    assert_eq!(
        EffortSpec::parse("effort:budget:256"),
        Some(EffortSpec::Budget(256))
    );
    assert_eq!(EffortSpec::parse("effort:invalid"), None);
}

#[test]
fn attachment_limit_matches_daemon_and_slash_attach_parses() {
    assert_eq!(MAX_ATTACHMENT_BYTES, 16 * 1024 * 1024);
    assert_eq!(
        parse_slash_command("/attach docs/diagram.png").expect("parse"),
        Some(SlashCommand::Attach("docs/diagram.png".to_owned()))
    );
    assert!(parse_slash_command("/attach").is_err());
}

#[test]
fn tabs_isolate_overrides_attachments_and_bounds_check_swap() {
    let mut state = ReplState::new(ReplConfig::default());
    state.register_initial_tab("conv-1".to_owned(), "repl".to_owned());
    // Out-of-bounds swap is a safe no-op.
    state.swap_active_with_tab(99);
    assert_eq!(state.active_tab, 0);
    // Active tab slot holds no stale ghost copy after register_initial_tab.
    state.push_entry(TranscriptEntry {
        id: "u0".to_owned(),
        role: TranscriptRole::User,
        visibility: MessageVisibility::UserVisible,
        text: "live title".to_owned(),
        reasoning: Vec::new(),
        tool_call_ids: Vec::new(),
    });
    assert_eq!(state.tabs[0].transcript.len(), 0);
    assert_eq!(
        state.tabs[0].display_title_with(&state.transcript),
        "live title"
    );

    state.layers.agent_override = Some("coder".to_owned());
    state.layers.model_override = Some(ModelSelector::Binding("fast".to_owned()));
    state.layers.effort_override = Some(EffortSpec::Effort("high".to_owned()));
    state.composer_insert_attachment(AttachmentItem {
        path: PathBuf::from("a.png"),
        source: AttachmentSource::File(PathBuf::from("a.png")),
        kind: "image",
        mime: "image/png",
        bytes: 42,
        digest: String::new(),
        stage: AttachmentStage::Staged,
    });
    let (idx, created) = state.open_or_focus_tab("conv-2".to_owned(), "second".to_owned(), None);
    assert!(created);
    assert_eq!(idx, 1);
    assert_eq!(
        state.conversation.conversation_id.as_deref(),
        Some("conv-2")
    );
    assert_eq!(state.tabs[0].conversation_id, "conv-1");
    assert_eq!(state.tabs[1].conversation_id, "conv-2");
    assert!(state.layers.agent_override.is_none());
    assert!(state.layers.model_override.is_none());
    assert!(state.layers.effort_override.is_none());
    assert_eq!(state.attachments.len(), 0);

    state.swap_active_with_tab(0);
    assert_eq!(
        state.conversation.conversation_id.as_deref(),
        Some("conv-1")
    );
    assert_eq!(state.tabs[0].conversation_id, "conv-1");
    assert_eq!(state.tabs[1].conversation_id, "conv-2");
    state.swap_active_with_tab(1);
    assert_eq!(
        state.conversation.conversation_id.as_deref(),
        Some("conv-2")
    );

    assert!(state.switch_to_tab(0));
    assert_eq!(
        state.conversation.conversation_id.as_deref(),
        Some("conv-1")
    );
    assert_eq!(state.tabs[0].conversation_id, "conv-1");
    assert_eq!(state.tabs[1].conversation_id, "conv-2");
    assert_eq!(state.layers.agent_override.as_deref(), Some("coder"));
    assert_eq!(state.attachments.len(), 1);
    assert_eq!(state.transcript.len(), 1);
}

#[test]
fn observe_page_handles_gap_duplicates_terminal_order_and_compaction_count() {
    let mut state = ReplState::new(ReplConfig::default());
    let mut exec = ActiveExecutionState::new("exec-1".to_owned());
    exec.cursor = Some(5);
    state.execution = Some(exec);

    assert_eq!(
        ExecutionPhaseView::from_wire("retry-waiting"),
        ExecutionPhaseView::Retrying
    );

    let gap_page: ObservePageWire = serde_json::from_str(
        r#"{
            "execution": "exec-1",
            "gap": true,
            "termination": "completed",
            "events": [
                { "cursor": 5, "event": "provisional-text-delta", "text": "dup" },
                { "cursor": 6, "event": "context-compacted", "strategy": "auto" }
            ]
        }"#,
    )
    .expect("json");
    assert!(apply_observe_page(&mut state, gap_page));
    assert_eq!(state.conversation.compactions_applied, 1);
    // Must NOT finalize yet because termination arrived alongside non-empty events without Terminal event.
    assert!(state.execution.is_some());
    assert!(!state.execution.as_ref().expect("exec").text.contains("dup"));

    let term_page: ObservePageWire = serde_json::from_str(
        r#"{
            "execution": "exec-1",
            "termination": "failed",
            "events": []
        }"#,
    )
    .expect("json");
    assert!(apply_observe_page(&mut state, term_page));
    assert!(state.execution.is_none());
    assert_eq!(state.local_notices.len(), 1);
}

#[test]
fn agent_completion_filters_by_session_policy() {
    let mut allow = BTreeSet::new();
    allow.insert("coder".to_owned());
    let cat = sample_catalog(SessionAgentPolicyView::WorkspaceAllowList(allow));
    let opts = suggest_arguments("/agent ", Some(&cat), None, &UiConfig::default(), &[]);
    let values: Vec<_> = opts.iter().map(|s| s.value.as_str()).collect();
    assert_eq!(values, vec!["/agent coder"]);

    let fixed = sample_catalog(SessionAgentPolicyView::Fixed("restricted".to_owned()));
    let opts_fixed = suggest_arguments("/agent ", Some(&fixed), None, &UiConfig::default(), &[]);
    let values_fixed: Vec<_> = opts_fixed.iter().map(|s| s.value.as_str()).collect();
    assert_eq!(values_fixed, vec!["/agent restricted"]);
}

#[test]
fn reasoning_summary_header_distinguishes_summary_from_full() {
    let mut state = ReplState::new(ReplConfig::default());
    state.push_entry(TranscriptEntry {
        id: "a1".to_owned(),
        role: TranscriptRole::Assistant,
        visibility: MessageVisibility::UserVisible,
        text: "answer".to_owned(),
        reasoning: vec![
            ReasoningBlock {
                index: 0,
                text: "sum text".to_owned(),
                is_summary: true,
                expanded: false,
            },
            ReasoningBlock {
                index: 1,
                text: "full text".to_owned(),
                is_summary: false,
                expanded: false,
            },
        ],
        tool_call_ids: Vec::new(),
    });
    let mut text = String::new();
    let area = ratatui::layout::Rect::new(0, 0, 100, 20);
    let mut buf = ratatui::buffer::Buffer::empty(area);
    render_state(&state, area, &mut buf);
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            text.push_str(buf[(x, y)].symbol());
        }
        text.push('\n');
    }
    assert!(text.contains("Thought summary"));
    assert!(text.contains("▸ Thought ·"));
}

#[test]
fn toggle_all_propagates_to_background_tabs_and_clear_records_watermark() {
    let mut state = ReplState::new(ReplConfig::default());
    state.register_initial_tab("conv-1".to_owned(), "one".to_owned());
    let card = state.ensure_tool_card("c1".to_owned(), "read".to_owned());
    card.expanded = false;
    state.push_entry(TranscriptEntry {
        id: "u1".to_owned(),
        role: TranscriptRole::User,
        visibility: MessageVisibility::UserVisible,
        text: "hello".to_owned(),
        reasoning: Vec::new(),
        tool_call_ids: Vec::new(),
    });
    state.push_local_notice(TranscriptEntry {
        id: "n1".to_owned(),
        role: TranscriptRole::System,
        visibility: MessageVisibility::UserVisible,
        text: "compaction: applied".to_owned(),
        reasoning: Vec::new(),
        tool_call_ids: Vec::new(),
    });
    let _ = state.open_or_focus_tab("conv-2".to_owned(), "two".to_owned(), None);
    assert!(state.toggle_all_tools());
    assert!(state.tabs[0].tools["c1"].expanded);

    assert!(state.switch_to_tab(0));
    state.clear_local_viewport();
    assert_eq!(state.cleared_server_entries, 1);
    assert_eq!(state.local_notices.len(), 0);
    assert_eq!(state.transcript.len(), 0);
}
