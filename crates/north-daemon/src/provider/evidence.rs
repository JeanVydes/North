//! Evaluate a trusted immutable ICR dataset for this effect, not for process startup forever.
//!
//! One binding path with one authority per property:
//! - ICR coordinates (offering and surface) make the registry the source of the
//!   wire, model, route, capabilities and quirks. If they do not resolve, the
//!   binding fails; it is never retried as declared coordinates.
//! - Declared coordinates describe a service the registry does not know. They are
//!   admitted only when no ICR coordinates are present, so two authorities never
//!   answer for the same property.
//! - The deployment, service commitment, authentication and credential always
//!   belong to the operator.

use super::ProviderError;
use icr::{
    Registry, ResolutionOutcome, ResolutionRequest, ResolvedContract,
    identity::{OfferingId, SurfaceId},
    knowledge::{Applicability, Knowledge, ValidityInterval},
    ledger::RegistrySchemaVersion,
    publication,
};
use jiff::Timestamp;
use norte::{
    Digest, ExecutionMode, GenerationCapabilities, InferenceOperation, ModelId, OperationTransport,
    ProviderId, WireFamily, http::Quirks,
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc, time::Duration};
use thiserror::Error;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Source {
    path: PathBuf,
    digest: Digest,
}

impl Source {
    pub(super) fn open(self) -> Result<Arc<Registry>, EvidenceError> {
        if !self.path.is_absolute() {
            return Err(EvidenceError::Revision);
        }
        let registry =
            Registry::load(&self.path).map_err(|e| EvidenceError::Registry(Box::new(e)))?;
        let version = RegistrySchemaVersion::new(RegistrySchemaVersion::CURRENT)
            .map_err(|_| EvidenceError::Revision)?;
        let snapshot = publication::generate(&registry, version, None)
            .map_err(|e| EvidenceError::Snapshot(Box::new(e)))?;
        if snapshot.manifest.dataset_digest != self.digest {
            return Err(EvidenceError::Revision);
        }
        Ok(Arc::new(registry))
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Selector {
    #[serde(default)]
    offering: Option<OfferingId>,
    #[serde(default)]
    surface: Option<SurfaceId>,
    pub(super) deployment: String,
    #[serde(default)]
    pub(super) conditions: Applicability,
    /// Operator coordinates for a service the registry does not describe.
    #[serde(default)]
    declared: Option<Declared>,
}

/// What the operator states about a service. Each field is a property the
/// operator can establish; with ICR coordinates present they may only complete
/// what the registry leaves unknown, never contradict it.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Declared {
    #[serde(default)]
    provider: Option<ProviderId>,
    #[serde(default)]
    wire: Option<WireFamily>,
    #[serde(default)]
    model: Option<ModelId>,
    #[serde(default)]
    pub(super) route: Option<String>,
    #[serde(default)]
    pub(super) capabilities: Option<GenerationCapabilities>,
    #[serde(default)]
    pub(super) quirks: Quirks,
}

/// Where the executable coordinates of one binding came from.
#[derive(Serialize)]
pub(super) enum Origin {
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

pub(super) struct Selection {
    pub(super) origin: Origin,
    /// The operator's conditions, narrowed to the instant of admission, for projection.
    pub(super) scope: Applicability,
    /// First instant at which a validity bound could change the resolved outcome.
    stable: Option<Timestamp>,
}

impl Selection {
    /// Whether the premises that can change with time still hold. The registry is an
    /// immutable snapshot and the contract identity is fixed at materialization, so
    /// only validity bounds can move; `stable` is the earliest of them.
    pub(super) fn still_valid(&self, now: Timestamp) -> bool {
        self.stable.is_none_or(|until| now < until)
    }

    /// Per-property precedence: ICR establishes the value, an operator
    /// declaration may complete it only when absent, and a different value is
    /// a contradiction rather than an override.
    pub(super) fn provider(&self) -> Result<&ProviderId, EvidenceError> {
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

    pub(super) fn wire(&self) -> Result<&WireFamily, EvidenceError> {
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

    pub(super) fn model(&self) -> Result<&ModelId, EvidenceError> {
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

/// The earliest validity bound of `scopes` that lies in the future of `now`.
fn stable_until<'a>(
    scopes: impl IntoIterator<Item = &'a Applicability>,
    now: Timestamp,
) -> Option<Timestamp> {
    let mut next: Option<Timestamp> = None;
    for scope in scopes {
        let validity = scope.validity();
        for bound in [validity.start(), validity.end()].into_iter().flatten() {
            if *bound > now && next.is_none_or(|seen| *bound < seen) {
                next = Some(*bound);
            }
        }
    }
    next
}

impl Selector {
    pub(super) fn resolve(
        &self,
        registry: &Registry,
        now: Timestamp,
    ) -> Result<Selection, EvidenceError> {
        if !self.conditions.is_valid_at(&now) {
            return Err(EvidenceError::NotApplicable);
        }
        if !matches!(
            self.conditions.execution.as_slice(),
            [] | [ExecutionMode::Stream]
        ) {
            return Err(EvidenceError::Unsupported);
        }
        match (&self.offering, &self.surface) {
            (Some(offering), Some(surface)) => self.resolve_registry(
                registry,
                now,
                offering,
                surface,
                self.declared.clone().map(Box::new),
            ),
            (None, None) => match &self.declared {
                Some(declared) => Ok(Selection {
                    origin: Origin::Declared(Box::new(declared.clone())),
                    scope: self.narrowed(now)?,
                    stable: stable_until(std::iter::once(&self.conditions), now),
                }),
                None => Err(EvidenceError::NotApplicable),
            },
            // Half an ICR request is not something the registry can answer.
            _ => Err(EvidenceError::Ambiguous),
        }
    }

    /// ICR contains both the requested interval AND the point of use. A grant which
    /// outlasts a particular assertion must not rule out a valid instant, nor extend it.
    fn narrowed(&self, now: Timestamp) -> Result<Applicability, EvidenceError> {
        let next = now
            .checked_add(Duration::from_nanos(1))
            .map_err(|_| EvidenceError::NotApplicable)?;
        let mut scope = self.conditions.clone();
        scope.validity = ValidityInterval::new(Some(now), Some(next))
            .map_err(|_| EvidenceError::NotApplicable)?;
        scope.execution = vec![ExecutionMode::Stream];
        Ok(scope)
    }

    fn resolve_registry(
        &self,
        registry: &Registry,
        now: Timestamp,
        offering: &OfferingId,
        surface: &SurfaceId,
        declared: Option<Box<Declared>>,
    ) -> Result<Selection, EvidenceError> {
        let scope = self.narrowed(now)?;
        let query = ResolutionRequest {
            offering: offering.clone(),
            surface: surface.clone(),
            operation: InferenceOperation::Generation,
            conditions: scope.clone(),
            as_of: now,
        };
        let contract = match icr::resolve(registry, &query)
            .map_err(|e| EvidenceError::Resolution(Box::new(e)))?
        {
            ResolutionOutcome::Resolved(contract) => contract,
            ResolutionOutcome::Ambiguous(_) => return Err(EvidenceError::Ambiguous),
            ResolutionOutcome::NotApplicable(_) => return Err(EvidenceError::NotApplicable),
        };
        let record = registry
            .offerings()
            .get(offering)
            .ok_or(EvidenceError::NotApplicable)?;
        let described = registry
            .surfaces()
            .get(surface)
            .ok_or(EvidenceError::NotApplicable)?;
        if record.provider != described.provider || described.wire != contract.wire {
            return Err(EvidenceError::Binding);
        }
        if !contract
            .quirks
            .iter()
            .all(|assertion| scope.is_within(&assertion.scope))
        {
            return Err(EvidenceError::Unknown);
        }
        let description = contract
            .operation_description
            .as_ref()
            .ok_or(EvidenceError::Unknown)?;
        if established(&description.transport)? != &OperationTransport::Http {
            return Err(EvidenceError::Unsupported);
        }
        let mut streaming = false;
        for mode in &description.execution {
            if let Some(mode) = known(mode)? {
                streaming |= mode == &ExecutionMode::Stream;
            }
        }
        if !streaming {
            return Err(EvidenceError::Unknown);
        }
        let contract_record = registry
            .contracts()
            .get(&contract.contract)
            .ok_or(EvidenceError::Binding)?;
        if !contract_record.applicability.is_valid_at(&now) {
            return Err(EvidenceError::NotApplicable);
        }
        let stable = stable_until(
            std::iter::once(&self.conditions)
                .chain(std::iter::once(&contract_record.applicability))
                .chain(contract.quirks.iter().map(|assertion| &assertion.scope)),
            now,
        );
        Ok(Selection {
            origin: Origin::Registry {
                contract,
                provider: record.provider.clone(),
                declared,
            },
            scope,
            stable,
        })
    }
}

pub(super) fn known<T>(value: &Knowledge<T>) -> Result<Option<&T>, EvidenceError> {
    match value {
        Knowledge::Established(claim) => Ok(Some(claim.value())),
        Knowledge::Unknown => Ok(None),
        Knowledge::Disputed(_) => Err(EvidenceError::Disputed),
    }
}

pub(super) fn established<T>(value: &Knowledge<T>) -> Result<&T, EvidenceError> {
    known(value)?.ok_or(EvidenceError::Unknown)
}

#[derive(Debug, Error)]
pub enum EvidenceError {
    #[error("registry input is invalid")]
    Registry(#[source] Box<icr::RegistryError>),
    #[error("registry snapshot failed")]
    Snapshot(#[source] Box<publication::PublicationError>),
    #[error("registry digest or schema does not match")]
    Revision,
    #[error("invalid resolution request")]
    Resolution(#[source] Box<icr::resolution::ResolutionError>),
    #[error("binding not applicable")]
    NotApplicable,
    #[error("ambiguous binding")]
    Ambiguous,
    #[error("binding identity mismatch")]
    Binding,
    #[error("required knowledge is absent")]
    Unknown,
    #[error("required claim is disputed")]
    Disputed,
    #[error("required capability is unsupported")]
    Unsupported,
}

pub(super) fn current() -> Result<Timestamp, ProviderError> {
    Timestamp::try_from(std::time::SystemTime::now())
        .map_err(|_| EvidenceError::NotApplicable.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(validity: &str) -> Applicability {
        serde_json::from_str(&format!(r#"{{"validity":{validity}}}"#)).expect("scope")
    }

    #[test]
    fn the_stable_horizon_is_the_earliest_future_bound() -> Result<(), Box<dyn std::error::Error>> {
        let now: Timestamp = "2026-12-17T09:00:00Z".parse()?;
        let unbounded = scope("{}");
        assert_eq!(stable_until([&unbounded], now), None);
        let past = scope(r#"{"start":"2020-01-01T00:00:00Z","end":"2021-01-01T00:00:00Z"}"#);
        let later = scope(r#"{"start":"2020-01-01T00:00:00Z","end":"2030-01-01T00:00:00Z"}"#);
        let sooner = scope(r#"{"start":"2027-01-01T00:00:00Z"}"#);
        assert_eq!(
            stable_until([&unbounded, &past, &later, &sooner], now),
            Some("2027-01-01T00:00:00Z".parse()?)
        );
        Ok(())
    }
}
