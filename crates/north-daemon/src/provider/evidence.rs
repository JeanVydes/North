//! Evaluate a trusted immutable ICR dataset for this effect, not for process startup forever.

use super::ProviderError;
use icr::{
    Registry, ResolutionOutcome, ResolutionRequest, ResolvedContract,
    identity::{OfferingId, SurfaceId},
    knowledge::{Applicability, Knowledge, ValidityInterval},
    ledger::RegistrySchemaVersion,
    publication,
};
use jiff::Timestamp;
use norte::{Digest, ExecutionMode, InferenceOperation, OperationTransport, ProviderId};
use serde::Deserialize;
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
    pub(super) offering: OfferingId,
    pub(super) surface: SurfaceId,
    pub(super) deployment: String,
    #[serde(default)]
    pub(super) conditions: Applicability,
}

pub(super) struct Selection {
    pub(super) contract: Box<ResolvedContract>,
    pub(super) provider: ProviderId,
    /// The operator's conditions, narrowed to the instant of admission, for projection.
    pub(super) scope: Applicability,
    /// The operator's conditions as requested, for later validity checks.
    conditions: Applicability,
    /// The resolved contract record's own applicability.
    validity: Applicability,
}

impl Selection {
    /// Re-checks only the premises that can change after admission. The registry is
    /// an immutable snapshot and the contract identity is fixed at materialization,
    /// so a full re-resolution would answer the same question from the same data.
    pub(super) fn still_valid(&self, now: Timestamp) -> bool {
        self.conditions.is_valid_at(&now) && self.validity.is_valid_at(&now)
    }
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
        // ICR contains both the requested interval AND the point of use. A grant which
        // outlasts a particular assertion must not rule out a valid instant, nor extend it.
        let next = now
            .checked_add(Duration::from_nanos(1))
            .map_err(|_| EvidenceError::NotApplicable)?;
        let mut scope = self.conditions.clone();
        scope.validity = ValidityInterval::new(Some(now), Some(next))
            .map_err(|_| EvidenceError::NotApplicable)?;
        scope.execution = vec![ExecutionMode::Stream];
        let query = ResolutionRequest {
            offering: self.offering.clone(),
            surface: self.surface.clone(),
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
        let offering = registry
            .offerings()
            .get(&self.offering)
            .ok_or(EvidenceError::NotApplicable)?;
        let surface = registry
            .surfaces()
            .get(&self.surface)
            .ok_or(EvidenceError::NotApplicable)?;
        if offering.provider != surface.provider || surface.wire != contract.wire {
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
        let validity = registry
            .contracts()
            .get(&contract.contract)
            .ok_or(EvidenceError::Binding)?
            .applicability
            .clone();
        if !validity.is_valid_at(&now) {
            return Err(EvidenceError::NotApplicable);
        }
        Ok(Selection {
            contract,
            provider: offering.provider.clone(),
            scope,
            conditions: self.conditions.clone(),
            validity,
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
