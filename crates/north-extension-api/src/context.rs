//! Initialization-only typed dependency access.

use crate::contract::ServiceContract;
use crate::directory::ExtensionDirectory;
use crate::error::CompositionError;
use crate::identity::{ExtensionId, ServiceId};
use std::any::{Any, TypeId};
use std::str::FromStr;
use std::sync::Arc;

/// How a typed service access must be resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolveMode {
    /// Exactly one compatible provider is required.
    Single,
    /// One provider when the declaration permits absence.
    Optional,
    /// Every compatible provider, for multi-provider declarations.
    All,
}

/// Where one resolved service came from.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ServiceOrigin {
    /// An installed extension, identified by its canonical identity from the
    /// host registry, never by the service itself.
    Extension(ExtensionId),
    /// The host itself. It is never attributed to a fabricated extension.
    Host,
}

/// One resolved erased service together with its authentic origin.
pub struct ResolvedService {
    origin: ServiceOrigin,
    value: Arc<dyn Any + Send + Sync>,
}

impl ResolvedService {
    /// Pairs a value with the origin the host registry established.
    #[must_use]
    pub fn new(origin: ServiceOrigin, value: Arc<dyn Any + Send + Sync>) -> Self {
        Self { origin, value }
    }

    /// The authentic origin.
    #[must_use]
    pub fn origin(&self) -> &ServiceOrigin {
        &self.origin
    }

    /// The erased service value.
    #[must_use]
    pub fn into_value(self) -> Arc<dyn Any + Send + Sync> {
        self.value
    }
}

/// One extension-provided service reference with authentic provenance.
pub struct ProvidedServiceRef<C: ServiceContract> {
    /// Canonical identity of the extension that published the service.
    pub provider: ExtensionId,
    /// The typed service instance.
    pub service: Arc<C::Service>,
}

/// Host-invoked factory producing a consumer-scoped service instance.
///
/// The host passes the consuming extension's authentic [`ExtensionId`].
pub type ScopedServiceFactory =
    Arc<dyn Fn(&ExtensionId) -> Arc<dyn Any + Send + Sync> + Send + Sync>;

/// Host-only bridge behind [`ExtensionContext`].
///
/// Implementations live in the trusted host composition root. Extension
/// consumers never implement or name this trait; it carries only erased,
/// already-typed service values across the initialization boundary.
pub trait CompositionAccess: Send {
    /// Stages one published service for the initializing extension.
    ///
    /// # Errors
    /// Returns `CompositionError` when the service is undeclared, duplicated, or its contract version does not match the manifest.
    fn publish(
        &mut self,
        service: &ServiceId,
        contract_type: TypeId,
        service_type: TypeId,
        version: &str,
        value: Arc<dyn Any + Send + Sync>,
    ) -> Result<(), CompositionError>;

    /// Stages one consumer-scoped published service for the initializing extension.
    ///
    /// # Errors
    /// Returns `CompositionError` when the service is undeclared, duplicated, or its contract version does not match the manifest.
    fn publish_scoped(
        &mut self,
        service: &ServiceId,
        contract_type: TypeId,
        service_type: TypeId,
        version: &str,
        factory: ScopedServiceFactory,
    ) -> Result<(), CompositionError>;

    /// Resolves services visible to the initializing extension.
    ///
    /// # Errors
    /// Returns `CompositionError` when the dependency is undeclared, missing, ambiguous, incompatible, or type-mismatched.
    fn resolve(
        &mut self,
        service: &ServiceId,
        contract_type: TypeId,
        service_type: TypeId,
        mode: ResolveMode,
    ) -> Result<Vec<ResolvedService>, CompositionError>;
}

/// Initialization-only access to declared dependencies.
///
/// The context borrows host composition state for the duration of one
/// initialization call. It is not a retained service locator: consumers keep
/// only the typed service references they received here.
pub struct ExtensionContext<'a> {
    directory: ExtensionDirectory,
    access: &'a mut dyn CompositionAccess,
}

impl<'a> ExtensionContext<'a> {
    /// Constructs a context from its assigned directory and host bridge.
    pub fn new(directory: ExtensionDirectory, access: &'a mut dyn CompositionAccess) -> Self {
        Self { directory, access }
    }

    /// The directory assigned to this extension instance.
    #[must_use]
    pub fn directory(&self) -> &ExtensionDirectory {
        &self.directory
    }

    /// Publishes one declared service implemented by this extension.
    ///
    /// # Errors
    /// Returns `CompositionError` when the service is undeclared, duplicated, or its contract version does not match the manifest.
    pub fn publish<C: ServiceContract>(
        &mut self,
        service: Arc<C::Service>,
    ) -> Result<(), CompositionError> {
        let id = contract_id::<C>()?;
        let value: Arc<dyn Any + Send + Sync> = Arc::new(service);
        self.access.publish(
            &id,
            TypeId::of::<C>(),
            TypeId::of::<C::Service>(),
            C::VERSION,
            value,
        )
    }

    /// Publishes one declared service whose instances are scoped per consumer.
    ///
    /// When a dependent extension resolves `C`, the host invokes `factory`
    /// with that consumer's authentic [`ExtensionId`].
    ///
    /// # Errors
    /// Returns `CompositionError` when the service is undeclared, duplicated, or its contract version does not match the manifest.
    pub fn publish_scoped<C, F>(&mut self, factory: F) -> Result<(), CompositionError>
    where
        C: ServiceContract,
        F: Fn(&ExtensionId) -> Arc<C::Service> + Send + Sync + 'static,
    {
        let id = contract_id::<C>()?;
        let erased: ScopedServiceFactory = Arc::new(move |consumer: &ExtensionId| {
            let service: Arc<C::Service> = factory(consumer);
            Arc::new(service) as Arc<dyn Any + Send + Sync>
        });
        self.access.publish_scoped(
            &id,
            TypeId::of::<C>(),
            TypeId::of::<C::Service>(),
            C::VERSION,
            erased,
        )
    }

    /// Receives the single compatible declared service.
    ///
    /// # Errors
    /// Returns `CompositionError` when no compatible provider is available or the contract type mismatches.
    pub fn require<C: ServiceContract>(&mut self) -> Result<Arc<C::Service>, CompositionError> {
        let id = contract_id::<C>()?;
        let values = self.access.resolve(
            &id,
            TypeId::of::<C>(),
            TypeId::of::<C::Service>(),
            ResolveMode::Single,
        )?;
        match values.into_iter().next() {
            Some(resolved) => downcast::<C>(&resolved.into_value(), &id),
            None => Err(CompositionError::MissingService(id)),
        }
    }

    /// Receives one declared service when its declaration permits absence.
    ///
    /// # Errors
    /// Returns `CompositionError` when the dependency is undeclared, ambiguous, or type-mismatched.
    pub fn optional<C: ServiceContract>(
        &mut self,
    ) -> Result<Option<Arc<C::Service>>, CompositionError> {
        let id = contract_id::<C>()?;
        let values = self.access.resolve(
            &id,
            TypeId::of::<C>(),
            TypeId::of::<C::Service>(),
            ResolveMode::Optional,
        )?;
        match values.into_iter().next() {
            Some(resolved) => Ok(Some(downcast::<C>(&resolved.into_value(), &id)?)),
            None => Ok(None),
        }
    }

    /// Receives every compatible provider of one declared service.
    ///
    /// # Errors
    /// Returns `CompositionError` when the dependency is undeclared or the declaration does not permit multiple providers.
    pub fn require_all<C: ServiceContract>(
        &mut self,
    ) -> Result<Vec<Arc<C::Service>>, CompositionError> {
        let id = contract_id::<C>()?;
        let values = self.access.resolve(
            &id,
            TypeId::of::<C>(),
            TypeId::of::<C::Service>(),
            ResolveMode::All,
        )?;
        let mut services = Vec::with_capacity(values.len());
        for resolved in values {
            services.push(downcast::<C>(&resolved.into_value(), &id)?);
        }
        Ok(services)
    }

    /// Receives every compatible provider with its authentic extension
    /// origin. Host-owned services have no extension origin and are rejected
    /// here rather than attributed to a fabricated identity.
    ///
    /// # Errors
    /// Returns `CompositionError` when the dependency is undeclared, the
    /// declaration does not permit multiple providers, a provider is
    /// host-owned, or the contract type mismatches.
    pub fn require_all_with_origin<C: ServiceContract>(
        &mut self,
    ) -> Result<Vec<ProvidedServiceRef<C>>, CompositionError> {
        let id = contract_id::<C>()?;
        let values = self.access.resolve(
            &id,
            TypeId::of::<C>(),
            TypeId::of::<C::Service>(),
            ResolveMode::All,
        )?;
        let mut services = Vec::with_capacity(values.len());
        for resolved in values {
            let ServiceOrigin::Extension(provider) = resolved.origin().clone() else {
                return Err(CompositionError::HostServiceWithoutExtensionOrigin(id));
            };
            let service = downcast::<C>(&resolved.into_value(), &id)?;
            services.push(ProvidedServiceRef { provider, service });
        }
        Ok(services)
    }
}

fn downcast<C: ServiceContract>(
    value: &Arc<dyn Any + Send + Sync>,
    service: &ServiceId,
) -> Result<Arc<C::Service>, CompositionError> {
    value
        .downcast_ref::<Arc<C::Service>>()
        .cloned()
        .ok_or_else(|| CompositionError::ContractTypeMismatch(service.clone()))
}

fn contract_id<C: ServiceContract>() -> Result<ServiceId, CompositionError> {
    ServiceId::from_str(C::ID).map_err(|_| CompositionError::InvalidContractId)
}
