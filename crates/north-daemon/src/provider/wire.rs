//! Select an installed SDK implementation by wire family, never by provider name.

use super::{ProviderError, evidence::EvidenceError};
use norte::{
    GenerationCapabilities, Model, WireFamily,
    http::{Endpoint, ModelBinding, Quirk},
    openai::{OpenAiChat, OpenAiResponses, WIRE_CHAT, WIRE_RESPONSES},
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

    /// The SDK's own operation-to-resource association for this wire.
    pub(super) fn generation_endpoint(self) -> Endpoint {
        match self {
            Self::Chat => OpenAiChat::generation_endpoint(),
            Self::Responses => OpenAiResponses::generation_endpoint(),
        }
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
