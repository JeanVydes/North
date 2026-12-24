//! Remote exposure policy oracles shared by observations and history reads.

use norte_core::{
    ContinuityScope, ContinuityToken, Message, Part, ReasoningPart, ReasoningVisibility, Role,
    TextPart, ToolResultPart, WireFamily,
};
use north_domain::{expose_message, expose_part, reasoning_exposed};

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn token() -> Check<ContinuityToken> {
    Ok(ContinuityToken::new(
        WireFamily::new("test.wire")?,
        ContinuityScope::Any,
        1,
        vec![1, 2, 3],
    ))
}

#[test]
fn reasoning_visibility_is_fail_closed() {
    assert!(reasoning_exposed(ReasoningVisibility::Full));
    assert!(reasoning_exposed(ReasoningVisibility::Summary));
    assert!(!reasoning_exposed(ReasoningVisibility::Redacted));
    assert!(!reasoning_exposed(ReasoningVisibility::Omitted));
}

#[test]
fn restricted_reasoning_is_withheld_even_inside_a_tool_result() -> Check {
    let nested = Part::Reasoning(ReasoningPart {
        visibility: ReasoningVisibility::Redacted,
        text: "secret nested reasoning".into(),
        continuity: Some(token()?),
    });
    let tool_result = Part::ToolResult(ToolResultPart {
        call_id: norte_core::CallId::new(),
        parts: vec![Part::Text(TextPart::new("visible")), nested],
        structured: None,
        is_error: false,
    });
    let Some(Part::ToolResult(result)) = expose_part(&tool_result) else {
        return Err("tool result was withheld".into());
    };
    assert_eq!(result.parts.len(), 1);
    assert!(matches!(
        result.parts.first(),
        Some(Part::Text(part)) if part.text == "visible"
    ));

    let message = Message::new(
        Role::Assistant,
        vec![
            Part::Text(TextPart {
                text: "kept".into(),
                citations: vec![],
                continuity: Some(token()?),
            }),
            Part::Reasoning(ReasoningPart {
                visibility: ReasoningVisibility::Omitted,
                text: "secret top-level reasoning".into(),
                continuity: Some(token()?),
            }),
            Part::ToolResult(ToolResultPart {
                call_id: norte_core::CallId::new(),
                parts: vec![Part::Reasoning(ReasoningPart {
                    visibility: ReasoningVisibility::Summary,
                    text: "summary".into(),
                    continuity: Some(token()?),
                })],
                structured: None,
                is_error: false,
            }),
        ],
    );
    let exposed = expose_message(&message);
    assert_eq!(exposed.parts.len(), 2);
    assert!(matches!(
        exposed.parts.first(),
        Some(Part::Text(part)) if part.text == "kept" && part.continuity.is_none()
    ));
    assert!(matches!(
        exposed.parts.get(1),
        Some(Part::ToolResult(result))
            if matches!(
                result.parts.first(),
                Some(Part::Reasoning(part))
                    if part.text == "summary" && part.continuity.is_none()
            )
    ));
    let rendered = serde_json::to_string(&exposed)?;
    assert!(!rendered.contains("secret"), "{rendered}");
    Ok(())
}
