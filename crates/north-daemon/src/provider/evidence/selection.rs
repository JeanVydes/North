//! The selected binding: its origin, its narrowed scope and its stability.

use super::EvidenceError;
use icr::{ResolvedContract, knowledge::Applicability};
use jiff::Timestamp;
use norte::{GenerationCapabilities, ModelId, ProviderId, WireFamily, http::Quirks};
use serde::{Deserialize, Serialize};

/// What the operator states about a service. Each field is a property the
/// operator can establish explicitly: an explicit value takes precedence over
/// the corresponding ICR knowledge, and an omitted property uses it.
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
        /// Operator declarations that may override or complete properties.
        declared: Option<Box<Declared>>,
    },
    /// The operator declared them without ICR coordinates.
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

    /// Whether the resolved contract still describes the service being executed.
    ///
    /// An operator override of provider, wire or model replaces that identity,
    /// so the contract's capabilities, quirks and base URL stop being evidence
    /// for the effective service. Equal coordinates do not prove identity, but
    /// an explicit different value proves it is no longer applicable.
    pub(crate) fn registry_identity_applies(&self) -> Result<bool, EvidenceError> {
        let Origin::Registry {
            contract,
            provider,
            declared,
        } = &self.origin
        else {
            return Ok(false);
        };
        let declared = declared.as_deref();
        Ok(declared
            .and_then(Declared::provider)
            .is_none_or(|value| value == provider)
            && declared
                .and_then(Declared::wire)
                .is_none_or(|value| value == &contract.wire)
            && declared
                .and_then(Declared::model)
                .is_none_or(|value| value == &contract.model_id))
    }

    /// Per-property precedence: an explicit operator value wins over ICR; an
    /// omitted property keeps the ICR knowledge; both omitted stays unknown.
    pub(crate) fn provider(&self) -> Result<&ProviderId, EvidenceError> {
        match &self.origin {
            Origin::Registry {
                provider, declared, ..
            } => Ok(declared
                .as_deref()
                .and_then(Declared::provider)
                .unwrap_or(provider)),
            Origin::Declared(declared) => declared.provider().ok_or(EvidenceError::Unknown),
        }
    }

    pub(crate) fn wire(&self) -> Result<&WireFamily, EvidenceError> {
        match &self.origin {
            Origin::Registry {
                contract, declared, ..
            } => Ok(declared
                .as_deref()
                .and_then(Declared::wire)
                .unwrap_or(&contract.wire)),
            Origin::Declared(declared) => declared.wire().ok_or(EvidenceError::Unknown),
        }
    }

    pub(crate) fn model(&self) -> Result<&ModelId, EvidenceError> {
        match &self.origin {
            Origin::Registry {
                contract, declared, ..
            } => Ok(declared
                .as_deref()
                .and_then(Declared::model)
                .unwrap_or(&contract.model_id)),
            Origin::Declared(declared) => declared.model().ok_or(EvidenceError::Unknown),
        }
    }
}
