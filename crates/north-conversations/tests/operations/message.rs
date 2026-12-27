//! Rich native-message assertion shared by the standard operation walk.

use super::support::Check;
use north_conversations::contract::EntryWire;

pub(super) fn assert_rich_entry(entry: &EntryWire) -> Check {
    let expected_args: serde_json::Value = serde_json::from_str("{\"n\":2}")?;
    let expected_structured: serde_json::Value = serde_json::from_str("{\"ok\":true}")?;
    assert_eq!(entry.message.parts.len(), 9);
    assert!(matches!(
        entry.message.parts.first(),
        Some(north_domain::Part::Text(part))
            if part.text == "rich"
                && part.citations.len() == 1
                && part.continuity.is_none()
    ));
    assert!(matches!(
        entry.message.parts.get(1),
        Some(north_domain::Part::Reasoning(part))
            if part.text == "why" && part.continuity.is_none()
    ));
    assert!(matches!(
        entry.message.parts.get(2),
        Some(north_domain::Part::Media(_))
    ));
    assert!(matches!(
        entry.message.parts.get(3),
        Some(north_domain::Part::ToolCall(part))
            if part.name.as_str() == "calc"
                && part.arguments == expected_args
                && part.continuity.is_none()
    ));
    assert!(matches!(
        entry.message.parts.get(4),
        Some(north_domain::Part::ToolResult(part))
            if part.parts.len() == 1
                && matches!(part.parts.first(), Some(north_domain::Part::Media(_)))
                && part.structured.as_ref() == Some(&expected_structured)
    ));
    assert!(matches!(
        entry.message.parts.get(5),
        Some(north_domain::Part::ProviderToolCall(part))
            if part.tool.namespace == "acme" && part.continuity.is_none()
    ));
    assert!(matches!(
        entry.message.parts.get(6),
        Some(north_domain::Part::ProviderToolResult(part))
            if part.tool.namespace == "acme" && part.continuity.is_none()
    ));
    assert!(matches!(
        entry.message.parts.get(7),
        Some(north_domain::Part::Refusal(part)) if part.text == "cannot"
    ));
    assert!(matches!(
        entry.message.parts.get(8),
        Some(north_domain::Part::Extension(part))
            if part.namespace == "acme.custom"
    ));
    Ok(())
}
