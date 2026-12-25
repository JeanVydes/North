//! Domain-defined interaction challenges and answers.
//!
//! Payloads are native Norte messages: a challenge supplies the complete
//! message it is about, and an input answer is the complete message the
//! client supplies in reply. Neither side is reduced to plain text — every
//! Norte part (media, tool calls and results, reasoning, extensions)
//! remains representable.
//!
//! Representable is not implemented: the stock host issues no
//! challenges and answers none (its interaction port rejects every
//! answer as explicitly unsupported), and no capability advertises
//! interaction support beyond the vocabulary itself. A future host
//! interaction producer must wire the port end to end before any of
//! this is negotiated as available.
use norte_core::Message;
use raep_types::{ExtensionInteraction, InteractionRoute};
use serde::{Deserialize, Serialize};

/// North interaction challenge.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
#[allow(
    clippy::large_enum_variant,
    reason = "challenges carry complete native messages inline"
)]
pub enum NorthInteractionRequest {
    /// Approval of the action described by the message.
    Approval(Message),
    /// Request for a message in reply to the supplied message.
    Input(Message),
    /// Extension-defined challenge.
    Extension(ExtensionInteraction),
}

/// North interaction answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
#[allow(
    clippy::large_enum_variant,
    reason = "answers carry complete native messages inline"
)]
pub enum NorthInteractionAnswer {
    /// Approval decision.
    Approval(bool),
    /// The message supplied in reply.
    Input(Message),
    /// Extension-defined answer.
    Extension(ExtensionInteraction),
}

impl raep_types::InteractionChallenge for NorthInteractionRequest {
    type Answer = NorthInteractionAnswer;

    fn route(&self) -> InteractionRoute {
        InteractionRoute::Application
    }

    fn accepts(&self, answer: &Self::Answer) -> bool {
        match (self, answer) {
            (Self::Approval(_), NorthInteractionAnswer::Approval(_))
            | (Self::Input(_), NorthInteractionAnswer::Input(_)) => true,
            (Self::Extension(request), NorthInteractionAnswer::Extension(answer)) => {
                request.name == answer.name
            }
            _ => false,
        }
    }
}
