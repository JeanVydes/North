//! The selected binding: its origin, its narrowed scope and its stability.

use super::EvidenceError;
use icr::{ResolvedContract, knowledge::Applicability};
use jiff::Timestamp;
use norte::{GenerationCapabilities, ModelId, ProviderId, WireFamily, http::Quirks};
use serde::{Deserialize, Serialize};

/// What the operator states about a service. Each field is a property the
/// operator can establish; with ICR coordinates present they may only complete
/// what the registry leaves unknown, never contradict it.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Declared {
    #[serde(default)]
    provider: Option<ProviderId>,
    #[serde(default)]
    wire: Option<WireFamily>,
    #[serde(default)]
    model: Option<ModelId>,
    #[serde(default)]
    pub(crate) route: Option<String>,
    #[serde(default)]
    pub(crate) capabilities: Option<GenerationCapabilities>,
    #[serde(default)]
    pub(crate) quirks: Quirks,
}

impl Declared {
    pub(crate) fn provider(&self) -> Option<&ProviderId> {
        self.provider.as_ref()
    }
    pub(crate) fn wire(&self) -> Option<&WireFamily> {
        self.wire.as_ref()
    }
    pub(crate) fn model(&self) -> Option<&ModelId> {
        self.model.as_ref()
    }
}

/// Where the executable coordinates of one binding came from.
#[derive(Serialize)]
pub(crate) enum Origin {
    /// The registry resolved them; the contract stays attached for identity.
    Registry {
        contract: Box<ResolvedContract>,
        provider: ProviderId,
        /// Operator declarations that may complete properties ICR leaves unknown.
        declared: Option<Box<Declared>>,
    },
    /// The operator declared them for a service absent from the registry.
    Declared(Box<Declared>),
}

pub(crate) struct Selection {
    pub(crate) origin: Origin,
    /// The operator's conditions, narrowed to the instant of admission, for projection.
    pub(crate) scope: Applicability,
    /// First instant at which a validity bound could change the resolved outcome.
    pub(crate) stable: Option<Timestamp>,
}

impl Selection {
    /// Whether the premises that can change with time still hold. The registry is an
    /// immutable snapshot and the contract identity is fixed at materialization, so
    /// only validity bounds can move; `stable` is the earliest of them.
    pub(crate) fn still_valid(&self, now: Timestamp) -> bool {
        self.stable.is_none_or(|until| now < until)
    }

    /// Per-property precedence: ICR establishes the value, an operator
    /// declaration may complete it only when absent, and a different value is
    /// a contradiction rather than an override.
    pub(crate) fn provider(&self) -> Result<&ProviderId, EvidenceError> {
        match &self.origin {
            Origin::Registry {
                provider, declared, ..
            } => {
                if declared
                    .as_ref()
                    .and_then(|declared| declared.provider.as_ref())
                    .is_some_and(|declared| declared != provider)
                {
                    return Err(EvidenceError::Disputed);
                }
                Ok(provider)
            }
            Origin::Declared(declared) => declared.provider.as_ref().ok_or(EvidenceError::Unknown),
        }
    }

    pub(crate) fn wire(&self) -> Result<&WireFamily, EvidenceError> {
        match &self.origin {
            Origin::Registry {
                contract, declared, ..
            } => {
                if declared
                    .as_ref()
                    .and_then(|declared| declared.wire.as_ref())
                    .is_some_and(|declared| declared != &contract.wire)
                {
                    return Err(EvidenceError::Disputed);
                }
                Ok(&contract.wire)
            }
            Origin::Declared(declared) => declared.wire.as_ref().ok_or(EvidenceError::Unknown),
        }
    }

    pub(crate) fn model(&self) -> Result<&ModelId, EvidenceError> {
        match &self.origin {
            Origin::Registry {
                contract, declared, ..
            } => {
                if declared
                    .as_ref()
                    .and_then(|declared| declared.model.as_ref())
                    .is_some_and(|declared| declared != &contract.model_id)
                {
                    return Err(EvidenceError::Disputed);
                }
                Ok(&contract.model_id)
            }
            Origin::Declared(declared) => declared.model.as_ref().ok_or(EvidenceError::Unknown),
        }
    }
}
