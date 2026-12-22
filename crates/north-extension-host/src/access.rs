//! Initialization-only erased service access behind the registry boundary.

use north_extension_api::{
    CompositionAccess, CompositionError, ExtensionId, ExtensionManifest, ResolveMode,
    ResolvedService, ScopedServiceFactory, ServiceId, ServiceOrigin,
};
use std::any::{Any, TypeId};
use std::collections::BTreeMap;
use std::sync::Arc;

type ErasedValue = Arc<dyn Any + Send + Sync>;

#[derive(Clone)]
pub(super) enum ServiceBinding {
    Shared(ErasedValue),
    Scoped(ScopedServiceFactory),
}

#[derive(Clone)]
pub(super) struct ErasedService {
    pub(super) origin: OriginKey,
    pub(super) version: semver::Version,
    pub(super) contract_type: TypeId,
    pub(super) service_type: TypeId,
    pub(super) binding: ServiceBinding,
}

/// Registry-local origin, converted to the public origin at the boundary.
#[derive(Clone)]
pub(super) enum OriginKey {
    Extension(ExtensionId),
    Host,
}

impl OriginKey {
    fn public(&self) -> ServiceOrigin {
        match self {
            Self::Extension(id) => ServiceOrigin::Extension(id.clone()),
            Self::Host => ServiceOrigin::Host,
        }
    }

    fn sort_key(&self) -> &str {
        match self {
            Self::Extension(id) => id.as_str(),
            Self::Host => "",
        }
    }
}

pub(super) struct InitAccess<'a> {
    pub(super) manifest: &'a ExtensionManifest,
    pub(super) visible: &'a BTreeMap<ServiceId, Vec<ErasedService>>,
    pub(super) host: &'a BTreeMap<ServiceId, Vec<ErasedService>>,
    pub(super) reserved: &'a std::collections::BTreeSet<ServiceId>,
    pub(super) staged: Vec<(ServiceId, ErasedService)>,
}

impl InitAccess<'_> {
    fn stage_binding(
        &mut self,
        service: &ServiceId,
        contract_type: TypeId,
        service_type: TypeId,
        version: &str,
        binding: ServiceBinding,
    ) -> Result<(), CompositionError> {
        if self.reserved.contains(service) {
            return Err(CompositionError::ReservedService(service.clone()));
        }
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
                origin: OriginKey::Extension(self.manifest.id().clone()),
                version: provided.version().clone(),
                contract_type,
                service_type,
                binding,
            },
        ));
        Ok(())
    }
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
        self.stage_binding(
            service,
            contract_type,
            service_type,
            version,
            ServiceBinding::Shared(value),
        )
    }

    fn publish_scoped(
        &mut self,
        service: &ServiceId,
        contract_type: TypeId,
        service_type: TypeId,
        version: &str,
        factory: ScopedServiceFactory,
    ) -> Result<(), CompositionError> {
        self.stage_binding(
            service,
            contract_type,
            service_type,
            version,
            ServiceBinding::Scoped(factory),
        )
    }

    fn resolve(
        &mut self,
        service: &ServiceId,
        contract_type: TypeId,
        service_type: TypeId,
        mode: ResolveMode,
    ) -> Result<Vec<ResolvedService>, CompositionError> {
        let Some(required) = self.manifest.requires().get(service) else {
            return Err(CompositionError::UndeclaredDependency(service.clone()));
        };
        let host: Vec<&ErasedService> = self
            .host
            .get(service)
            .map(|entries| {
                entries
                    .iter()
                    .filter(|entry| required.version_requirement().matches(&entry.version))
                    .collect()
            })
            .unwrap_or_default();
        let mut candidates = compatible(self.visible, service, required.version_requirement());
        candidates.extend(host);
        candidates.sort_by(|a, b| a.origin.sort_key().cmp(b.origin.sort_key()));
        let cardinality = required.cardinality();
        let consumer = self.manifest.id();
        match mode {
            ResolveMode::Single => {
                if !cardinality.permits_multiple() && candidates.len() > 1 {
                    return Err(CompositionError::AmbiguousService(service.clone()));
                }
                if cardinality.permits_multiple() {
                    // require asks for one value; multi-provider declarations
                    // must use require_all instead of an arbitrary choice.
                    return Err(CompositionError::CardinalityMisuse(service.clone()));
                }
                checked_values(candidates, consumer, service, contract_type, service_type)
            }
            ResolveMode::Optional => {
                if cardinality.permits_multiple() {
                    return Err(CompositionError::CardinalityMisuse(service.clone()));
                }
                if candidates.is_empty()
                    && matches!(cardinality, north_extension_api::Cardinality::ExactlyOne)
                {
                    return Err(CompositionError::MissingService(service.clone()));
                }
                checked_values(candidates, consumer, service, contract_type, service_type)
            }
            ResolveMode::All => {
                if !cardinality.permits_multiple() {
                    return Err(CompositionError::CardinalityMisuse(service.clone()));
                }
                checked_values(candidates, consumer, service, contract_type, service_type)
            }
        }
    }
}

fn compatible<'a>(
    visible: &'a BTreeMap<ServiceId, Vec<ErasedService>>,
    service: &ServiceId,
    requirement: &semver::VersionReq,
) -> Vec<&'a ErasedService> {
    visible
        .get(service)
        .map(|entries| {
            entries
                .iter()
                .filter(|entry| requirement.matches(&entry.version))
                .collect()
        })
        .unwrap_or_default()
}

fn checked_values(
    candidates: Vec<&ErasedService>,
    consumer: &ExtensionId,
    service: &ServiceId,
    contract_type: TypeId,
    service_type: TypeId,
) -> Result<Vec<ResolvedService>, CompositionError> {
    let mut out = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        if candidate.contract_type != contract_type || candidate.service_type != service_type {
            return Err(CompositionError::ContractTypeMismatch(service.clone()));
        }
        let value = match &candidate.binding {
            ServiceBinding::Shared(value) => value.clone(),
            ServiceBinding::Scoped(factory) => factory(consumer),
        };
        out.push(ResolvedService::new(candidate.origin.public(), value));
    }
    Ok(out)
}
