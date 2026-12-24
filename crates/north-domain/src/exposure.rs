//! Canonical remote exposure policy for native Norte content.
//!
//! The same policy is applied to live observations and to remotely read
//! conversation history, so a part that cannot be observed during execution
//! cannot become accessible through a later history read:
//!
//! - Opaque continuity tokens are host-internal replay material and are
//!   removed from every exposed part, recursively through nested tool results.
//! - Reasoning is exposed only when the provider made it available as `Full`
//!   or `Summary`; `Redacted` and `Omitted` reasoning parts are withheld
//!   entirely, including when nested inside a tool result.
//! - Every current native part kind (text, media, tool calls/results, provider
//!   tools, refusals, extensions) is preserved in original order, with its
//!   citations and metadata. Any future non-exhaustive part variant is
//!   withheld by default rather than exposed without a policy decision.

use norte_core::{Message, Part, ReasoningVisibility};

/// Whether a reasoning visibility may be exposed remotely.
///
/// Fails closed for any future non-exhaustive visibility value.
#[must_use]
pub fn reasoning_exposed(visibility: ReasoningVisibility) -> bool {
    matches!(
        visibility,
        ReasoningVisibility::Full | ReasoningVisibility::Summary
    )
}

/// Applies the remote exposure policy to one native part.
///
/// Returns `None` when the whole part must be withheld. For every retained
/// part, continuity tokens are removed recursively, including inside
/// [`norte_core::ToolResultPart`] parts.
#[must_use]
pub fn expose_part(source: &Part) -> Option<Part> {
    match source.clone() {
        Part::Text(mut part) => {
            part.continuity = None;
            Some(Part::Text(part))
        }
        Part::Reasoning(mut part) => {
            if !reasoning_exposed(part.visibility) {
                return None;
            }
            part.continuity = None;
            Some(Part::Reasoning(part))
        }
        Part::ToolCall(mut part) => {
            part.continuity = None;
            Some(Part::ToolCall(part))
        }
        Part::ProviderToolCall(mut part) => {
            part.continuity = None;
            Some(Part::ProviderToolCall(part))
        }
        Part::ProviderToolResult(mut part) => {
            part.continuity = None;
            Some(Part::ProviderToolResult(part))
        }
        Part::ToolResult(mut part) => {
            part.parts = part.parts.iter().filter_map(expose_part).collect();
            Some(Part::ToolResult(part))
        }
        Part::Media(part) => Some(Part::Media(part)),
        Part::Refusal(part) => Some(Part::Refusal(part)),
        Part::Extension(part) => Some(Part::Extension(part)),
        // `Part` is non-exhaustive. A future variant must receive an explicit
        // exposure decision before it can cross the remote boundary.
        _ => None,
    }
}

/// Applies the remote exposure policy to a complete native message.
///
/// The message envelope (role, origin, cache class) is preserved; only
/// parts rejected by [`expose_part`] are removed, and every retained part is
/// sanitized.
#[must_use]
pub fn expose_message(message: &Message) -> Message {
    let mut exposed = message.clone();
    exposed.parts = message.parts.iter().filter_map(expose_part).collect();
    exposed
}
