//! The selected binding: its origin, its narrowed scope and its stability.

use super::EvidenceError;
use icr::records::QuirkCategory;
use icr::{ResolvedContract, knowledge::Applicability};
use jiff::Timestamp;
use norte::{
    CacheMechanism, Feature, Modality, ModalityLimits, ModelId, ProviderId, ReasoningEffort,
    StreamingGranularity, StructuredOutputMode, SupportedParam, ToolKind, WireFamily, http::Quirks,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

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
    pub(crate) base_url: Option<Url>,
    #[serde(default)]
    pub(crate) capabilities: Option<PartialCapabilities>,
    #[serde(default)]
    pub(crate) quirks: Option<PartialQuirks>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PartialQuirks {
    #[serde(default)]
    pub(crate) replace: Option<Quirks>,
    #[serde(default)]
    pub(crate) categories: Vec<QuirkCategoryOverride>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QuirkCategoryOverride {
    pub(crate) category: QuirkCategory,
    pub(crate) value: Option<norte::http::Quirk>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PartialCapabilities {
    #[serde(default)]
    pub(crate) modalities: Option<PartialModalities>,
    #[serde(default)]
    pub(crate) generation: Option<PartialGeneration>,
    #[serde(default)]
    pub(crate) reasoning: Option<PartialReasoning>,
    #[serde(default)]
    pub(crate) tool_kinds: Option<BTreeSet<ToolKind>>,
    #[serde(default)]
    pub(crate) features: Option<BTreeSet<Feature>>,
    #[serde(default)]
    pub(crate) streaming: Option<StreamingGranularity>,
    #[serde(default)]
    pub(crate) structured_output: Option<BTreeSet<StructuredOutputMode>>,
    #[serde(default)]
    pub(crate) cache: Option<BTreeSet<CacheMechanism>>,
    #[serde(default)]
    pub(crate) max_context: Option<u64>,
    #[serde(default)]
    pub(crate) max_input: Option<u64>,
    #[serde(default)]
    pub(crate) max_output: Option<u64>,
    #[serde(default)]
    pub(crate) min_output: Option<u64>,
    #[serde(default)]
    pub(crate) max_cache_breakpoints: Option<u8>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PartialModalities {
    #[serde(default)]
    pub(crate) input: Option<BTreeMap<Modality, ModalityLimits>>,
    #[serde(default)]
    pub(crate) output: Option<BTreeSet<Modality>>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PartialGeneration {
    #[serde(default)]
    pub(crate) supported: Option<BTreeSet<SupportedParam>>,
    #[serde(default)]
    pub(crate) complete: Option<bool>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PartialReasoning {
    #[serde(default)]
    pub(crate) supported: Option<bool>,
    #[serde(default)]
    pub(crate) can_disable: Option<bool>,
    #[serde(default)]
    pub(crate) efforts: Option<BTreeSet<ReasoningEffort>>,
    #[serde(default)]
    pub(crate) default_effort: Option<ReasoningEffort>,
    #[serde(default)]
    pub(crate) supports_budget: Option<bool>,
    #[serde(default)]
    pub(crate) max_budget: Option<u32>,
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
    pub(crate) fn base_url(&self) -> Option<&Url> {
        self.base_url.as_ref()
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
    /// First instant at which an operator-supplied validity bound expires.
    pub(crate) stable: Option<Timestamp>,
    /// First instant at which the selected registry evidence could expire.
    pub(crate) evidence_stable: Option<Timestamp>,
}

impl Selection {
    /// Whether the premises that can change with time still hold. The registry is an
    /// immutable snapshot; its validity bounds matter only while it describes this service.
    pub(crate) fn still_valid(&self, now: Timestamp) -> bool {
        self.stable.is_none_or(|until| now < until)
            && (!self.registry_identity_applies()
                || self.evidence_stable.is_none_or(|until| now < until))
    }

    /// Whether the resolved contract still describes the service being executed.
    ///
    /// An operator override of service identity or base URL makes the contract's
    /// remaining properties inapplicable. Equal coordinates do not establish
    /// identity; a differing explicit value does establish replacement.
    pub(crate) fn registry_identity_applies(&self) -> bool {
        let Origin::Registry {
            contract,
            provider,
            declared,
        } = &self.origin
        else {
            return false;
        };
        let declared = declared.as_deref();
        declared
            .and_then(Declared::provider)
            .is_none_or(|value| value == provider)
            && declared
                .and_then(Declared::wire)
                .is_none_or(|value| value == &contract.wire)
            && declared
                .and_then(Declared::model)
                .is_none_or(|value| value == &contract.model_id)
            && declared.and_then(Declared::base_url).is_none_or(|value| {
                contract
                    .base_url
                    .as_established()
                    .is_some_and(|claim| claim.value() == value)
            })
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
