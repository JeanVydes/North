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
    Registry, ResolutionOutcome, ResolutionRequest,
    identity::{OfferingId, SurfaceId},
    knowledge::{Applicability, Knowledge, ValidityInterval, earliest_validity_bound},
    ledger::RegistrySchemaVersion,
    publication,
};
use jiff::Timestamp;
use norte::{Digest, ExecutionMode, InferenceOperation, OperationTransport};
use serde::Deserialize;

mod selection;
pub(super) use selection::{Declared, Origin, Selection};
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
                Some(declared) => {
                    Self::reject_known_declared(registry, declared)?;
                    Ok(Selection {
                        origin: Origin::Declared(Box::new(declared.clone())),
                        scope: self.narrowed(now)?,
                        stable: earliest_validity_bound(std::iter::once(&self.conditions), &now),
                    })
                }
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

    /// Declared-only is for services absent from the registry. Omitting ICR
    /// coordinates must not bypass established registry precedence.
    fn reject_known_declared(
        registry: &Registry,
        declared: &Declared,
    ) -> Result<(), EvidenceError> {
        let (Some(provider), Some(wire), Some(model)) =
            (declared.provider(), declared.wire(), declared.model())
        else {
            return Ok(());
        };
        let known = registry.offerings().values().any(|offering| {
            offering.provider == *provider
                && offering.bindings.iter().any(|binding| {
                    binding.model_id == *model
                        && registry
                            .contracts()
                            .get(&binding.contract)
                            .is_some_and(|contract| contract.wire.family == *wire)
                })
        });
        if known {
            return Err(EvidenceError::Disputed);
        }
        Ok(())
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
        let stable = contract.stable_until(registry, &self.conditions, &now);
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
