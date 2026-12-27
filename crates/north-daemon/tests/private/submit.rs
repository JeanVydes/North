//! Inference submission boundary: complete native messages survive, only
//! the North selection part is removed, and nothing is reduced to text.

use super::text::submit_message;
use super::*;
use norte::{
    ExtensionPart, MediaKind, MediaPart, MediaSource, MimeType, Part, Role, TextPart,
    ToolResultPart,
};
use north_selection::{BindingAlias, Selection};

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn selection_part(alias: &str) -> Check<Part> {
    let selection = Selection {
        binding: BindingAlias::new(alias)?,
    };
    let content = selection.extension_content()?;
    Ok(Part::Extension(ExtensionPart {
        namespace: content.name.to_string(),
        data: content.payload,
    }))
}

#[test]
fn complete_message_is_forwarded_with_only_selection_removed() -> Check {
    let media = Part::Media(MediaPart::new(
        MediaKind::Image,
        MediaSource::Url("https://example.test/image.png".into()),
        MimeType::new("image/png")?,
    ));
    let tool = Part::ToolResult(ToolResultPart::text(norte::CallId::new(), "tool output"));
    let original = norte::Message::new(
        Role::Developer,
        vec![
            Part::Text(TextPart::new("describe")),
            selection_part("primary")?,
            media.clone(),
            tool.clone(),
        ],
    );
    let (submitted, selected) = submit_message(&original)?;
    assert_eq!(selected.as_ref().map(BindingAlias::as_str), Some("primary"));
    assert_eq!(submitted.role, Role::Developer);
    assert_eq!(
        submitted.parts,
        vec![Part::Text(TextPart::new("describe")), media, tool]
    );
    // The input message is not mutated.
    assert_eq!(original.parts.len(), 4);
    Ok(())
}

#[test]
fn non_text_messages_without_selection_are_forwarded() -> Check {
    let media = Part::Media(MediaPart::new(
        MediaKind::Image,
        MediaSource::Url("https://example.test/image.png".into()),
        MimeType::new("image/png")?,
    ));
    let message = norte::Message::new(Role::User, vec![media.clone()]);
    let (submitted, selected) = submit_message(&message)?;
    assert!(selected.is_none());
    assert_eq!(submitted.role, Role::User);
    assert_eq!(submitted.parts, vec![media]);
    Ok(())
}

#[test]
fn selection_only_or_repeated_or_oversized_is_rejected() -> Check {
    let only_selection = norte::Message::new(Role::User, vec![selection_part("primary")?]);
    assert!(matches!(
        submit_message(&only_selection),
        Err(RuntimeError::Unsupported)
    ));
    let repeated = norte::Message::new(
        Role::User,
        vec![
            Part::Text(TextPart::new("text")),
            selection_part("primary")?,
            selection_part("primary")?,
        ],
    );
    assert!(matches!(
        submit_message(&repeated),
        Err(RuntimeError::Unsupported)
    ));
    let oversize = "x".repeat(super::text::MAX_SUBMIT_BYTES);
    let huge = norte::Message::new(Role::User, vec![Part::Text(TextPart::new(oversize))]);
    assert!(matches!(
        submit_message(&huge),
        Err(RuntimeError::Unsupported)
    ));
    Ok(())
}
