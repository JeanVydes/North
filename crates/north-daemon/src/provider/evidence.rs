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
        let record = registry
            .contracts()
            .get(&contract.contract)
            .ok_or(EvidenceError::Binding)?;
        if !record.applicability.is_valid_at(&now) {
            return Err(EvidenceError::NotApplicable);
        }
        let stable = stable_until(
            std::iter::once(&self.conditions)
                .chain(std::iter::once(&record.applicability))
                .chain(contract.quirks.iter().map(|assertion| &assertion.scope)),
            now,
        );
        Ok(Selection {
            contract,
            provider: offering.provider.clone(),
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
