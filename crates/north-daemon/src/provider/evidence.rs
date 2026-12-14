//! Read only the operator-selected registry. Knowledge constrains the binding;
//! it cannot supply an endpoint, credentials, permissions, or an execution mode.

use std::path::{Path, PathBuf};

use icr::{
    Registry, ResolutionOutcome, ResolutionRequest, ResolvedContract, knowledge::Knowledge,
    ledger::RegistrySchemaVersion, publication,
};
use norte::{
    Digest, ExecutionMode, InferenceOperation, Modality, ModelId, OperationTransport, ProviderId,
    openai::WIRE_CHAT,
};
use serde::Deserialize;
use thiserror::Error;

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Selection {
    Explicit {},
    Icr {
        registry: PathBuf,
        digest: Digest,
        request: Box<ResolutionRequest>,
    },
}

#[derive(Debug, Error)]
pub(crate) enum EvidenceError {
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

/// Compute the official canonical digest of the same immutable registry that
/// resolution will use, not a second read of a potentially changed directory.
fn load(path: &Path, digest: &Digest) -> Result<Registry, EvidenceError> {
    if !path.is_absolute() {
        return Err(EvidenceError::Revision);
    }
    let registry = Registry::load(path).map_err(|e| EvidenceError::Registry(Box::new(e)))?;
    let version = RegistrySchemaVersion::new(RegistrySchemaVersion::CURRENT)
        .map_err(|_| EvidenceError::Revision)?;
    let snapshot = publication::generate(&registry, version, None)
        .map_err(|e| EvidenceError::Snapshot(Box::new(e)))?;
    if &snapshot.manifest.dataset_digest != digest {
        return Err(EvidenceError::Revision);
    }
    Ok(registry)
}

impl Selection {
    /// Only validated stream queries can execute. An omitted mode and an
    /// explicit stream mode have the same effective selection. Typed IDs and
    /// timestamps cannot have empty encodings; empty fields denote absence.
    pub(super) fn fingerprint(&self, mut field: impl FnMut(&[u8])) {
        let Self::Icr {
            digest, request, ..
        } = self
        else {
            field(b"explicit");
            return;
        };
        field(b"icr/stream");
        field(digest.as_bytes());
        field(request.offering.as_str().as_bytes());
        field(request.surface.as_str().as_bytes());
        field(request.operation.as_str().as_bytes());
        field(request.as_of.to_string().as_bytes());
        let scope = &request.conditions;
        for condition in [&scope.region, &scope.access_tier, &scope.deployment] {
            field(
                condition
                    .as_ref()
                    .map_or("", |value| value.as_str())
                    .as_bytes(),
            );
        }
        for instant in [scope.validity.start(), scope.validity.end()] {
            field(
                instant
                    .map(ToString::to_string)
                    .as_deref()
                    .unwrap_or_default()
                    .as_bytes(),
            );
        }
    }

    pub(super) fn verify(
        &self,
        provider: &ProviderId,
        model: &ModelId,
    ) -> Result<(), EvidenceError> {
        let Self::Icr {
            registry,
            digest,
            request,
        } = self
        else {
            return Ok(());
        };
        let dataset = load(registry, digest)?;
        let offering = dataset
            .offerings()
            .get(&request.offering)
            .ok_or(EvidenceError::NotApplicable)?;
        if &offering.provider != provider || request.operation != InferenceOperation::Generation {
            return Err(EvidenceError::Binding);
        }
        let execution = request.conditions.execution.as_slice();
        if !matches!(execution, [] | [ExecutionMode::Stream]) {
            return Err(EvidenceError::Unsupported);
        }
        let mut query = request.as_ref().clone();
        query.conditions.execution = vec![ExecutionMode::Stream];
        let outcome =
            icr::resolve(&dataset, &query).map_err(|e| EvidenceError::Resolution(Box::new(e)))?;
        match outcome {
            ResolutionOutcome::Resolved(contract) => check_contract(&contract, model),
            ResolutionOutcome::NotApplicable(_) => Err(EvidenceError::NotApplicable),
            ResolutionOutcome::Ambiguous(_) => Err(EvidenceError::Ambiguous),
        }
    }
}

fn established<T>(claim: Option<&Knowledge<T>>) -> Result<&T, EvidenceError> {
    match claim {
        Some(Knowledge::Established(fact)) => Ok(fact.value()),
        Some(Knowledge::Disputed(_)) => Err(EvidenceError::Disputed),
        Some(Knowledge::Unknown) | None => Err(EvidenceError::Unknown),
    }
}

fn check_contract(contract: &ResolvedContract, model: &ModelId) -> Result<(), EvidenceError> {
    if &contract.model_id != model || !contract.wire.matches_any(&[WIRE_CHAT]) {
        return Err(EvidenceError::Binding);
    }
    // This initial composition has no authorized quirk overrides. Never silently
    // ignore an applicable wire deviation or widen the operator's declared route.
    if !contract.quirks.is_empty() {
        return Err(EvidenceError::Unsupported);
    }
    let description = contract
        .operation_description
        .as_ref()
        .ok_or(EvidenceError::Unknown)?;
    if established(Some(&description.transport))? != &OperationTransport::Http {
        return Err(EvidenceError::Unsupported);
    }
    check_stream(&description.execution)?;
    let generation = contract.generation.as_ref().ok_or(EvidenceError::Unknown)?;
    for modalities in [&generation.input, &generation.output] {
        if !*established(modalities.get(&Modality::Text))? {
            return Err(EvidenceError::Unsupported);
        }
    }
    Ok(())
}

fn check_stream(modes: &[Knowledge<ExecutionMode>]) -> Result<(), EvidenceError> {
    let mut available = false;
    for claim in modes {
        match claim {
            Knowledge::Disputed(_) => return Err(EvidenceError::Disputed),
            Knowledge::Established(fact) if fact.value() == &ExecutionMode::Stream => {
                available = true;
            }
            _ => {}
        }
    }
    if available {
        Ok(())
    } else {
        Err(EvidenceError::Unknown)
    }
}

#[cfg(test)]
mod tests {
    use super::{EvidenceError, check_stream, established};
    use icr::knowledge::Knowledge;

    #[test]
    fn unknown_is_not_unsupported_and_cannot_enable_streaming() {
        assert!(matches!(
            established::<bool>(None),
            Err(EvidenceError::Unknown)
        ));
        assert!(matches!(
            established(Some(&Knowledge::<bool>::Unknown)),
            Err(EvidenceError::Unknown)
        ));
        assert!(matches!(
            check_stream(&[Knowledge::Unknown]),
            Err(EvidenceError::Unknown)
        ));
        assert!(matches!(check_stream(&[]), Err(EvidenceError::Unknown)));
    }
}
