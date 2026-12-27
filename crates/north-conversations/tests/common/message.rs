//! Rich native message fixture containing every Norte part family.

/// Builds one assistant message containing every Norte part family, with
/// continuity tokens embedded in every holder that supports them.
pub(crate) fn rich_message() -> Result<norte_core::Message, Box<dyn std::error::Error>> {
    use norte_core::{
        Citation, CitationSource, ContinuityScope, ContinuityToken, ExtensionPart, MediaKind,
        MediaPart, MediaSource, Message, MimeType, Part, ProviderTool, ProviderToolCallPart,
        ProviderToolResultPart, ReasoningPart, ReasoningVisibility, RefusalPart, Role, TextPart,
        ToolCallPart, ToolResultPart, WireFamily,
    };
    let token = ContinuityToken::new(
        WireFamily::new("test.wire")?,
        ContinuityScope::Any,
        1,
        vec![1, 2, 3],
    );
    let call = norte_core::CallId::new();
    let media = Part::Media(MediaPart::new(
        MediaKind::Image,
        MediaSource::Url("https://example.test/image.png".into()),
        MimeType::new("image/png")?,
    ));
    let tool_call = Part::ToolCall(ToolCallPart {
        call_id: call,
        name: norte_core::ToolName::new("calc")?,
        arguments: serde_json::from_str("{\"n\":2}")?,
        continuity: Some(token.clone()),
    });
    let tool_result = Part::ToolResult(ToolResultPart {
        call_id: call,
        parts: vec![media.clone()],
        structured: Some(serde_json::from_str("{\"ok\":true}")?),
        is_error: false,
    });
    let provider = ProviderTool {
        namespace: "acme".into(),
        name: "search".into(),
    };
    let provider_call = Part::ProviderToolCall(ProviderToolCallPart {
        call_id: call,
        tool: provider.clone(),
        input: serde_json::from_str("{}")?,
        continuity: Some(token.clone()),
    });
    let provider_result = Part::ProviderToolResult(ProviderToolResultPart {
        call_id: call,
        tool: provider,
        output: serde_json::from_str("{}")?,
        citations: vec![],
        continuity: Some(token.clone()),
    });
    let text = Part::Text(TextPart {
        text: "rich".into(),
        citations: vec![Citation {
            source: CitationSource::Url("https://example.test/source".into()),
            title: Some("source".into()),
        }],
        continuity: Some(token.clone()),
    });
    let reasoning = Part::Reasoning(ReasoningPart {
        visibility: ReasoningVisibility::Full,
        text: "why".into(),
        continuity: Some(token.clone()),
    });
    let refusal = Part::Refusal(RefusalPart {
        text: "cannot".into(),
    });
    let extension = Part::Extension(ExtensionPart {
        namespace: "acme.custom".into(),
        data: serde_json::from_str("{\"k\":1}")?,
    });
    Ok(Message::new(
        Role::Assistant,
        vec![
            text,
            reasoning,
            media,
            tool_call,
            tool_result,
            provider_call,
            provider_result,
            refusal,
            extension,
        ],
    ))
}
