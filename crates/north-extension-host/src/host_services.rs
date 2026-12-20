//! Host-owned typed services provided to extensions during initialization.

use crate::access::{ErasedService, OriginKey};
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
            value: Arc::new(service),
        });
        Ok(())
    }
}

/// Trusted source of host-owned services for extension initialization.
pub trait HostServiceSource: Send + Sync {
    /// Every service identity the host may provide. Extensions may never
    /// publish these identities.
    fn provided(&self) -> BTreeSet<ServiceId>;

    /// Services visible to one extension, honoring its authority.
    ///
    /// # Errors
    /// Returns a typed host error when the view cannot be constructed.
    fn services_for(&self, extension: &ExtensionId) -> Result<HostServiceSet, HostError>;
}

/// Host services that provide nothing; used where no host service exists.
#[derive(Default)]
pub struct NoHostServices;

impl HostServiceSource for NoHostServices {
    fn provided(&self) -> BTreeSet<ServiceId> {
        BTreeSet::new()
    }

    fn services_for(&self, _extension: &ExtensionId) -> Result<HostServiceSet, HostError> {
        Ok(HostServiceSet::new())
    }
}
