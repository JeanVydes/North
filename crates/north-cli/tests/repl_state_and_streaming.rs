//! Tests for streaming observation reconciliation, reasoning collapse toggle,
//! provenance visibility filtering, `CallId` tool cards, context budget, and attachments.

use north_cli::repl::client::{ObservePageWire, apply_observe_page};
use north_cli::repl::config::ReplConfig;
use north_cli::repl::precedence::{CatalogBinding, ReasoningCapsView};
use north_cli::repl::state::{
    AttachmentValidationError, BudgetConfidenceView, CompactionNotice, MAX_ATTACHMENT_BYTES,
    MAX_ATTACHMENTS, MessageVisibility, ReplState, ToolCardStatus, TranscriptEntry, TranscriptRole,
    detect_mime, stage_attachment,
};
use std::path::Path;

#[test]
fn observe_page_reconciles_streaming_reasoning_tools_budget_and_compaction()
-> Result<(), Box<dyn std::error::Error>> {
    let mut state = ReplState::new(ReplConfig::default());
    let live_raw = r#"{
        "execution": "exec-1",
        "termination": null,
        "next_cursor": 8,
        "events": [
            {"cursor": 1, "event": "provisional-reasoning-delta", "index": 0, "text": "thinking..."},
            {"cursor": 2, "event": "provisional-text-delta", "index": 0, "text": "hello "},
            {"cursor": 3, "event": "provisional-text-delta", "index": 0, "text": "world"},
            {"cursor": 4, "event": "provisional-tool-call-started", "index": 1, "call_id": "c1", "name": "shell"},
            {"cursor": 5, "event": "tool-progress", "call_id": "c1", "stream": "stderr", "message": "warn\n"},
            {"cursor": 6, "event": "tool-settled", "call_id": "c1", "status": "completed", "duration_ms": 42},
            {"cursor": 7, "event": "context-budget-updated", "used_tokens": 2500, "limit_tokens": 10000, "remaining_tokens": 7500, "percent_used": 25, "confidence": "exact", "source": "usage"},
            {"cursor": 8, "event": "context-compacted", "from_segment": "s1", "to_segment": "s2", "covered_messages": 4, "strategy": "boundary"}
        ]
    }"#;
    let page: ObservePageWire = serde_json::from_str(live_raw)?;
    apply_observe_page(&mut state, page);

    let exec = state.execution.as_ref().ok_or("missing execution")?;
    assert_eq!(exec.text, "hello world");
    assert_eq!(exec.reasoning.len(), 1);
    assert!(!exec.reasoning.first().is_some_and(|r| r.expanded));
    assert!(state.toggle_latest_reasoning());
    assert!(
        state
            .execution
            .as_ref()
            .and_then(|e| e.reasoning.first())
            .is_some_and(|r| r.expanded)
    );

    let card = state.tools.get("c1").ok_or("missing tool card c1")?;
    assert_eq!(card.status, ToolCardStatus::Completed);
    assert_eq!(card.duration_ms, Some(42));
    assert_eq!(card.output.len(), 1);
    assert!(card.output.first().is_some_and(|l| l.is_stderr));

    assert_eq!(state.budget.used_tokens, 2500);
    assert_eq!(state.budget.limit_tokens, Some(10_000));
    assert_eq!(state.budget.confidence, BudgetConfidenceView::Exact);
    assert!((state.budget.ratio() - 0.25).abs() < f64::EPSILON);

    assert!(matches!(
        state.conversation.last_compaction,
        Some(CompactionNotice::ContextCompacted { .. })
    ));

    let term_raw = r#"{
        "execution": "exec-1",
        "termination": "completed",
        "next_cursor": 9,
        "events": [
            {"cursor": 9, "event": "terminal", "outcome": {"execution": "exec-1", "termination": "completed"}}
        ]
    }"#;
    let term_page: ObservePageWire = serde_json::from_str(term_raw)?;
    apply_observe_page(&mut state, term_page);
    assert!(state.execution.is_none());
    assert_eq!(state.transcript.len(), 2);
    assert_eq!(
        state.transcript.first().map(|e| e.text.as_str()),
        Some("hello world")
    );
    assert_eq!(
        state.transcript.get(1).map(|e| (e.role, e.id.as_str())),
        Some((TranscriptRole::Tool, "c1"))
    );

    // Terminal reason with empty events array still finalizes the execution cleanly.
    let mut empty_term_state = ReplState::new(ReplConfig::default());
    let mut exec2 = north_cli::repl::state::ActiveExecutionState::new("exec-2".to_owned());
    exec2.push_text_delta("done");
    empty_term_state.execution = Some(exec2);
    let empty_term_raw =
        r#"{"execution":"exec-2","termination":"completed","next_cursor":2,"events":[]}"#;
    let empty_term: ObservePageWire = serde_json::from_str(empty_term_raw)?;
    apply_observe_page(&mut empty_term_state, empty_term);
    assert!(empty_term_state.execution.is_none());
    assert_eq!(empty_term_state.transcript.len(), 1);
    Ok(())
}

#[test]
fn provenance_visibility_rules_isolate_main_transcript() {
    let mut state = ReplState::new(ReplConfig::default());
    state.push_entry(TranscriptEntry {
        id: "1".to_owned(),
        role: TranscriptRole::Extension,
        visibility: MessageVisibility::Internal,
        text: "SECRET-INTERNAL".to_owned(),
        reasoning: Vec::new(),
        tool_call_ids: Vec::new(),
    });
    state.push_entry(TranscriptEntry {
        id: "2".to_owned(),
        role: TranscriptRole::Extension,
        visibility: MessageVisibility::ActivityOnly,
        text: "indexed 12 files".to_owned(),
        reasoning: Vec::new(),
        tool_call_ids: Vec::new(),
    });
    state.push_entry(TranscriptEntry {
        id: "3".to_owned(),
        role: TranscriptRole::Extension,
        visibility: MessageVisibility::UserVisible,
        text: "build finished".to_owned(),
        reasoning: Vec::new(),
        tool_call_ids: Vec::new(),
    });

    assert_eq!(state.transcript.len(), 1);
    assert_eq!(
        state.transcript.first().map(|e| e.text.as_str()),
        Some("build finished")
    );
    assert_eq!(state.activity_line.as_deref(), Some("indexed 12 files"));
}

#[test]
fn attachment_magic_detection_limits_and_modality_gating() -> Result<(), Box<dyn std::error::Error>>
{
    let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];
    let jpg = [0xFF, 0xD8, 0xFF, 0xE0, 0, 0];
    let webp = *b"RIFF\x00\x00\x00\x00WEBP";
    let gif = *b"GIF89a";
    let pdf = *b"%PDF-1.7\n";

    assert_eq!(detect_mime(&png), Some(("image", "image/png")));
    assert_eq!(detect_mime(&jpg), Some(("image", "image/jpeg")));
    assert_eq!(detect_mime(&webp), Some(("image", "image/webp")));
    assert_eq!(detect_mime(&gif), Some(("image", "image/gif")));
    assert_eq!(detect_mime(&pdf), Some(("document", "application/pdf")));
    assert_eq!(detect_mime(b"plain text"), None);

    let text_only = CatalogBinding {
        alias: "txt".to_owned(),
        provider: "acme".to_owned(),
        model: "text-only".to_owned(),
        is_default: true,
        max_context: None,
        input_modalities: vec!["text".to_owned()],
        modality_limits: Vec::new(),
        reasoning: ReasoningCapsView {
            supported: false,
            can_disable: true,
            efforts: Vec::new(),
            default_effort: None,
            supports_budget: false,
            max_budget: None,
        },
    };
    let path = Path::new("shot.png");
    assert!(matches!(
        stage_attachment(path, &png, 128, MAX_ATTACHMENTS, None),
        Err(AttachmentValidationError::TooMany)
    ));
    assert!(matches!(
        stage_attachment(path, &png, 0, 0, None),
        Err(AttachmentValidationError::Empty)
    ));
    assert!(matches!(
        stage_attachment(path, &png, MAX_ATTACHMENT_BYTES.saturating_add(1), 0, None),
        Err(AttachmentValidationError::TooLarge { .. })
    ));
    assert!(matches!(
        stage_attachment(path, b"nope", 12, 0, None),
        Err(AttachmentValidationError::UnsupportedMime)
    ));
    assert!(matches!(
        stage_attachment(path, &png, 128, 0, Some(&text_only)),
        Err(AttachmentValidationError::ModalityUnsupported { .. })
    ));
    let ok = stage_attachment(path, &pdf, 256, 0, None)?;
    assert_eq!(ok.mime, "application/pdf");
    Ok(())
}

#[test]
fn repl_client_error_maps_standard_not_found_and_denied_variants() {
    use north_cli::repl::client::ReplClientError;
    use north_client::{ClientCoreError, ProtocolRejection};
    use north_domain::{ErrorCode, StandardErrorCode};
    use raep_net::NetworkError;

    let not_found: ClientCoreError<NetworkError> = ClientCoreError::Rejected(ProtocolRejection {
        code: ErrorCode::Standard(StandardErrorCode::NotFound),
        message: "target is not available".to_owned(),
        replay_gap: None,
    });
    assert!(matches!(
        ReplClientError::from(not_found),
        ReplClientError::NotFound(ref msg) if msg.contains("target is not available")
    ));

    for code in [
        StandardErrorCode::Forbidden,
        StandardErrorCode::Unauthorized,
    ] {
        let denied: ClientCoreError<NetworkError> = ClientCoreError::Rejected(ProtocolRejection {
            code: ErrorCode::Standard(code),
            message: "access denied".to_owned(),
            replay_gap: None,
        });
        assert!(matches!(
            ReplClientError::from(denied),
            ReplClientError::Denied(_)
        ));
    }
}
