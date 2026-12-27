//! North message observations and activity vocabulary.
use super::NorthMessageId;
use raep_types::ExtensionName;
use serde::{Deserialize, Serialize};

/// Incremental visible output of one North message.
///
/// Content semantics are owned by the Norte SDK: every native
/// [`StreamEvent`](norte_core::StreamEvent) is carried verbatim, so text,
/// reasoning, refusal, tool-call, media, provider-tool, citation,
/// continuity, safety, logprob and response-metadata events all survive
/// with their part indices and payloads intact. This envelope adds only
/// the framing the native stream does not carry — the identity of the
/// message being opened and closed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
#[allow(
    clippy::large_enum_variant,
    reason = "native stream events are carried inline without loss"
)]
pub enum NorthMessageEvent {
    /// A visible message opened.
    Opened(NorthMessageId),
    /// One native Norte stream event, unchanged.
    Stream(norte_core::StreamEvent),
    /// The visible message closed; its accumulated parts are complete.
    Closed(NorthMessageId),
}

/// One kind of observable activity in North.
///
/// Activities are content-free presence markers, derived from the native
/// stream and interaction kinds the host actually observes; the content
/// itself travels in message, tool and interaction events.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum NorthActivity {
    /// Generating output.
    Generating,
    /// Exposed reasoning.
    Reasoning,
    /// Running a tool call.
    ToolExecution(norte_core::CallId),
    /// Waiting for an interaction answer.
    AwaitingInteraction,
    /// Extension-defined activity.
    Extension(ExtensionName),
}
