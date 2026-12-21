//! Host-owned typed services provided to extensions during initialization.

use crate::access::{ErasedService, OriginKey, ServiceBinding};
use crate::error::HostError;
use north_extension_api::{CompositionError, ExtensionId, ServiceContract, ServiceId};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Host-owned services visible to one extension during initialization.
///
/// Built by the trusted composition root; extensions never construct it.
#[derive(Default)]
pub struct HostServiceSet {
    pub(crate) entries: BTreeMap<ServiceId, Vec<ErasedService>>,
}

impl HostServiceSet {
    /// An empty set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Moves every service of another set into this one.
    pub fn merge(&mut self, other: Self) {
        for (id, mut entries) in other.entries {
            self.entries.entry(id).or_default().append(&mut entries);
        }
    }

    /// Provides one typed host-owned service under its contract identity.
    ///
    /// # Errors
    /// Returns a composition error when the contract constants are invalid.
    pub fn provide<C: ServiceContract>(
        &mut self,
        service: Arc<C::Service>,
    ) -> Result<(), HostError> {
        let id = std::str::FromStr::from_str(C::ID)
            .map_err(|_| HostError::Composition(CompositionError::InvalidContractId))?;
        let version = semver::Version::parse(C::VERSION)
            .map_err(|_| HostError::Composition(CompositionError::InvalidContractId))?;
        self.entries.entry(id).or_default().push(ErasedService {
            origin: OriginKey::Host,
            version,
            contract_type: std::any::TypeId::of::<C>(),
            service_type: std::any::TypeId::of::<C::Service>(),
            binding: ServiceBinding::Shared(Arc::new(service)),
        });
        Ok(())
    }
}

/// One host-owned service identity with its semantic version.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct HostServiceDeclaration {
    id: ServiceId,
    version: semver::Version,
}

impl HostServiceDeclaration {
    /// Declares one contract implemented by the host.
    ///
    /// # Errors
    /// Returns a composition error when the contract constants are invalid.
    pub fn new<C: ServiceContract>() -> Result<Self, HostError> {
        let id = std::str::FromStr::from_str(C::ID)
            .map_err(|_| HostError::Composition(CompositionError::InvalidContractId))?;
        let version = semver::Version::parse(C::VERSION)
            .map_err(|_| HostError::Composition(CompositionError::InvalidContractId))?;
        Ok(Self { id, version })
    }

    /// Declares a host service from validated parts.
    #[must_use]
    pub fn from_parts(id: ServiceId, version: semver::Version) -> Self {
        Self { id, version }
    }

    /// Canonical service identity.
    #[must_use]
    pub fn id(&self) -> &ServiceId {
        &self.id
    }

    /// Semantic contract version.
    #[must_use]
    pub fn version(&self) -> &semver::Version {
        &self.version
    }
}

/// Trusted source of host-owned services for extension initialization.
pub trait HostServiceSource: Send + Sync {
    /// Every service the host may provide, with its version. Extensions may
    /// never publish these identities.
    fn provided(&self) -> BTreeSet<HostServiceDeclaration>;

    /// Services visible to one extension, honoring its authority.
    ///
    /// # Errors
    /// Returns a typed host error when the view cannot be constructed.
    fn services_for(&self, extension: &ExtensionId) -> Result<HostServiceSet, HostError>;

    /// Supplies services using the host-validated manifest of the recipient.
    ///
    /// # Errors
    /// Returns an error when the authorized view cannot be constructed.
    fn services_for_manifest(
        &self,
        manifest: &north_extension_api::ExtensionManifest,
    ) -> Result<HostServiceSet, HostError> {
        self.services_for(manifest.identity().id())
    }
}

/// Host services that provide nothing; used where no host service exists.
#[derive(Default)]
pub struct NoHostServices;

impl HostServiceSource for NoHostServices {
    fn provided(&self) -> BTreeSet<HostServiceDeclaration> {
        BTreeSet::new()
    }

    fn services_for(&self, _extension: &ExtensionId) -> Result<HostServiceSet, HostError> {
        Ok(HostServiceSet::new())
    }
}
