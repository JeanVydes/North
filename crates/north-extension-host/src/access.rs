//! Initialization-only erased service access behind the registry boundary.

use north_extension_api::{
    CompositionAccess, CompositionError, ExtensionId, ExtensionManifest, ResolveMode, ServiceId,
};
use std::any::{Any, TypeId};
use std::collections::BTreeMap;
use std::sync::Arc;

type ErasedValue = Arc<dyn Any + Send + Sync>;

#[derive(Clone)]
pub(super) struct ErasedService {
    pub(super) provider: ExtensionId,
    pub(super) version: semver::Version,
    pub(super) contract_type: TypeId,
    pub(super) service_type: TypeId,
    pub(super) value: ErasedValue,
}

pub(super) struct InitAccess<'a> {
    pub(super) manifest: &'a ExtensionManifest,
    pub(super) visible: &'a BTreeMap<ServiceId, Vec<ErasedService>>,
    pub(super) staged: Vec<(ServiceId, ErasedService)>,
}

impl CompositionAccess for InitAccess<'_> {
    fn publish(
        &mut self,
        service: &ServiceId,
        contract_type: TypeId,
        service_type: TypeId,
        version: &str,
        value: ErasedValue,
    ) -> Result<(), CompositionError> {
        let Some(provided) = self.manifest.provides().get(service) else {
            return Err(CompositionError::UndeclaredPublication(service.clone()));
        };
        let parsed =
            semver::Version::parse(version).map_err(|_| CompositionError::InvalidContractId)?;
        if parsed != *provided.version() {
            return Err(CompositionError::IncompatibleVersion(service.clone()));
        }
        if self.staged.iter().any(|(id, _)| id == service) {
            return Err(CompositionError::DuplicatePublication(service.clone()));
        }
        self.staged.push((
            service.clone(),
            ErasedService {
                provider: self.manifest.id().clone(),
                version: provided.version().clone(),
                contract_type,
                service_type,
                value,
            },
        ));
        Ok(())
    }

    fn resolve(
        &mut self,
        service: &ServiceId,
        contract_type: TypeId,
        service_type: TypeId,
        mode: ResolveMode,
    ) -> Result<Vec<ErasedValue>, CompositionError> {
        let Some(required) = self.manifest.requires().get(service) else {
            return Err(CompositionError::UndeclaredDependency(service.clone()));
        };
        let candidates = compatible(self.visible, service, required.version_requirement());
        match mode {
            ResolveMode::Single => {
                if !required.cardinality().permits_multiple() && candidates.len() > 1 {
                    return Err(CompositionError::AmbiguousService(service.clone()));
                }
                if required.cardinality().permits_multiple() {
                    // require asks for one value; multi-provider declarations
                    // must use require_all instead of an arbitrary choice.
                    return Err(CompositionError::CardinalityMisuse(service.clone()));
                }
                checked_values(candidates, service, contract_type, service_type)
            }
            ResolveMode::Optional => {
                if required.cardinality().permits_multiple() {
                    return Err(CompositionError::CardinalityMisuse(service.clone()));
                }
                if candidates.is_empty()
                    && matches!(
                        required.cardinality(),
                        north_extension_api::Cardinality::ExactlyOne
                    )
                {
                    return Err(CompositionError::MissingService(service.clone()));
                }
                checked_values(candidates, service, contract_type, service_type)
            }
            ResolveMode::All => {
                if !required.cardinality().permits_multiple() {
                    return Err(CompositionError::CardinalityMisuse(service.clone()));
                }
                checked_values(candidates, service, contract_type, service_type)
            }
        }
    }
}

fn compatible<'a>(
    visible: &'a BTreeMap<ServiceId, Vec<ErasedService>>,
    service: &ServiceId,
    requirement: &semver::VersionReq,
) -> Vec<&'a ErasedService> {
    let mut found: Vec<&ErasedService> = visible
        .get(service)
        .map(|entries| {
            entries
                .iter()
                .filter(|entry| requirement.matches(&entry.version))
                .collect()
        })
        .unwrap_or_default();
    found.sort_by(|a, b| a.provider.cmp(&b.provider));
    found
}

fn checked_values(
    candidates: Vec<&ErasedService>,
    service: &ServiceId,
    contract_type: TypeId,
    service_type: TypeId,
) -> Result<Vec<ErasedValue>, CompositionError> {
    let mut out = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        if candidate.contract_type != contract_type || candidate.service_type != service_type {
            return Err(CompositionError::ContractTypeMismatch(service.clone()));
        }
        out.push(candidate.value.clone());
    }
    Ok(out)
}
