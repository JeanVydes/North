//! Select an installed SDK implementation by wire family, never by provider name.

use super::{ProviderError, evidence::EvidenceError};
use norte::{
    GenerationCapabilities, InferenceOperation, Model, WireFamily,
    http::{Endpoint, ModelBinding, Quirk},
    openai::{OpenAiChat, OpenAiResponses, WIRE_CHAT, WIRE_RESPONSES, presets},
};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(super) enum Adapter {
    Chat,
    Responses,
}

impl Adapter {
    pub(super) fn for_wire(family: &WireFamily) -> Result<Self, EvidenceError> {
        if family.matches_any(&[WIRE_CHAT]) {
            Ok(Self::Chat)
        } else if family.matches_any(&[WIRE_RESPONSES]) {
            Ok(Self::Responses)
        } else {
            Err(EvidenceError::Unsupported)
        }
    }

    pub(super) fn generation_endpoint(self) -> Result<Endpoint, ProviderError> {
        // Reuse only the SDK's native operation-to-resource association. The
        // commercial preset's destination, identity and authentication are not grants.
        let preset = match self {
            Self::Chat => presets::chat()?,
            Self::Responses => presets::responses()?,
        };
        let mut candidates = preset
            .routes()
            .iter()
            .filter(|r| r.operation == Some(InferenceOperation::Generation));
        let endpoint = candidates
            .next()
            .ok_or(EvidenceError::Unsupported)?
            .endpoint;
        if candidates.next().is_some() {
            return Err(EvidenceError::Ambiguous.into());
        }
        Ok(endpoint)
    }

    pub(super) fn supports(self, value: &Quirk) -> bool {
        match self {
            Self::Chat => OpenAiChat::supports(value),
            Self::Responses => OpenAiResponses::supports(value),
        }
    }

    pub(super) fn bind(
        self,
        binding: ModelBinding,
        facts: GenerationCapabilities,
    ) -> Result<Arc<dyn Model>, ProviderError> {
        match self {
            Self::Chat => Ok(Arc::new(OpenAiChat::new(binding, facts)?)),
            Self::Responses => Ok(Arc::new(OpenAiResponses::new(binding, facts)?)),
        }
    }
}
