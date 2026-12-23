//! Generic host-owned operation contribution and runtime admission.
//!
//! Extensions register their own RAEP operations through a bounded capability.
//! The host owns the registry, derives execution identity, performs behavior
//! admission and enforces authorization; an extension never receives an
//! administrative registry handle or a supervisor.

use crate::inference::InferenceServices;
use north_extension_api::{CompositionError, ExtensionId, ExtensionManifest};
use north_extension_host::{HostError, HostServiceDeclaration, HostServiceSet, HostServiceSource};
use north_operation_api::{
    Behavior, OperationContract, OperationContractId, OperationContributor, OperationError,
    OperationRegistrar, OperationSource, ScopeCheck,
};
use north_runtime::supervisor::Supervisor;
use north_runtime::{Owner, Store};
use raep_server::OperationRegistry;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

#[path = "operations/admission.rs"]
mod admission;

/// Host services reserved by the operation contribution capability.
///
/// # Errors
/// Returns a composition error only if the canonical contract constants are invalid.
pub(super) fn reserved_declarations() -> Result<BTreeSet<HostServiceDeclaration>, CompositionError>
{
    Ok(BTreeSet::from([HostServiceDeclaration::new::<
        OperationContract,
    >()
    .map_err(|_| CompositionError::InvalidContractId)?]))
}

/// Registry entries installed by extensions in one daemon instance.
struct OperationState {
    registry: Option<OperationRegistry>,
    sources: Vec<(ExtensionId, OperationContractId, Arc<dyn OperationSource>)>,
    failed: bool,
}

/// Host-owned operation capability for one daemon instance.
pub(crate) struct OperationServices<S: Store> {
    state: Arc<Mutex<OperationState>>,
    behavior: Behavior,
    revoked: CancellationToken,
    reserved: BTreeSet<HostServiceDeclaration>,
    marker: std::marker::PhantomData<fn() -> S>,
}

impl<S: Store + Send + Sync + 'static> OperationServices<S> {
    /// Composes the capability over the daemon's operation registry.
    ///
    /// # Errors
    /// Returns a composition error only if the canonical contract constants
    /// are invalid.
    pub(crate) fn new(
        registry: OperationRegistry,
        supervisor: &Supervisor<S>,
        owner: &Owner,
        revoked: CancellationToken,
    ) -> Result<Self, CompositionError> {
        let behavior = Behavior::new(Arc::new(admission::Admit {
            supervisor: supervisor.clone(),
            owner: owner.clone(),
        }));
        Ok(Self {
            state: Arc::new(Mutex::new(OperationState {
                registry: Some(registry),
                sources: Vec::new(),
                failed: false,
            })),
            behavior,
            revoked,
            reserved: reserved_declarations()?,
            marker: std::marker::PhantomData,
        })
    }

    fn handle(&self, manifest: &ExtensionManifest) -> OperationHandle {
        OperationHandle {
            state: Arc::clone(&self.state),
            behavior: self.behavior.clone(),
            revoked: self.revoked.clone(),
            manifest: manifest.clone(),
        }
    }

    /// Closes contributions and returns the final registry and authorization.
    pub(crate) fn finish(
        self,
        composed: impl Fn(&ScopeCheck) -> bool + Send + Sync + 'static,
    ) -> Result<
        (
            OperationRegistry,
            impl Fn(&ScopeCheck) -> bool + Send + Sync + 'static,
        ),
        OperationError,
    > {
        let mut state = self.state.lock().map_err(|_| OperationError::Unavailable)?;
        if state.failed {
            return Err(OperationError::Unauthorized);
        }
        let registry = state.registry.take().ok_or(OperationError::Unavailable)?;
        drop(state);
        let state = Arc::clone(&self.state);
        let revoked = self.revoked;
        let permits = move |check: &ScopeCheck| {
            if revoked.is_cancelled() {
                return false;
            }
            let Ok(state) = state.lock() else {
                return false;
            };
            let source = state
                .sources
                .iter()
                .find(|(_, id, _)| check.operation.as_ref() == Some(id))
                .map(|(_, _, source)| Arc::clone(source));
            drop(state);
            if let Some(source) = source {
                source.authorize(check)
            } else {
                composed(check)
            }
        };
        Ok((registry, permits))
    }
}

impl<S: Store + Send + Sync + 'static> HostServiceSource for OperationServices<S> {
    fn provided(&self) -> BTreeSet<HostServiceDeclaration> {
        self.reserved.clone()
    }

    fn services_for(&self, _extension: &ExtensionId) -> Result<HostServiceSet, HostError> {
        Ok(HostServiceSet::new())
    }

    fn services_for_manifest(
        &self,
        manifest: &ExtensionManifest,
    ) -> Result<HostServiceSet, HostError> {
        let mut set = HostServiceSet::new();
        set.provide::<OperationContract>(Arc::new(self.handle(manifest)))?;
        Ok(set)
    }
}

/// One extension's authorized view of the operation capability.
struct OperationHandle {
    state: Arc<Mutex<OperationState>>,
    behavior: Behavior,
    revoked: CancellationToken,
    manifest: ExtensionManifest,
}

impl OperationContributor for OperationHandle {
    fn contribute(&self, source: Arc<dyn OperationSource>) -> Result<(), OperationError> {
        if self.revoked.is_cancelled() {
            return Err(OperationError::Unavailable);
        }
        // Take exclusive ownership while invoking contributor code outside the lock.
        let mut registry = {
            let mut state = self.state.lock().map_err(|_| OperationError::Unavailable)?;
            if state.failed || state.sources.len() >= 16 {
                return Err(OperationError::Unavailable);
            }
            state.registry.take().ok_or(OperationError::Unavailable)?
        };
        let previous: BTreeSet<_> = registry
            .descriptors()
            .map(|entry| entry.id.clone())
            .collect();
        let (result, failed) = {
            let mut registrar = OperationRegistrar::new(&mut registry, self.behavior.clone());
            let result = source.register(&mut registrar);
            (result, registrar.failed())
        };
        let installed: Vec<_> = registry
            .descriptors()
            .filter(|entry| !previous.contains(&entry.id))
            .map(|entry| entry.id.clone())
            .collect();
        let authorized = installed.first().is_some_and(|id| {
            self.manifest
                .provides()
                .iter()
                .any(|(service, declaration)| {
                    service.as_str() == id.name.as_str()
                        && declaration.version().to_string() == id.version.as_str()
                })
        });
        let mut state = self.state.lock().map_err(|_| OperationError::Unavailable)?;
        if result.is_err()
            || failed
            || !authorized
            || installed.len() != 1
            || self.revoked.is_cancelled()
        {
            state.failed = true;
            return result.and(Err(OperationError::Unauthorized));
        }
        let id = installed
            .into_iter()
            .next()
            .ok_or(OperationError::Unauthorized)?;
        state.sources.push((self.manifest.id().clone(), id, source));
        state.registry = Some(registry);
        Ok(())
    }
}

/// Inference and operation host services of one daemon instance.
pub(crate) struct HostServices<S: Store> {
    pub(crate) inference: InferenceServices<S>,
    pub(crate) operations: OperationServices<S>,
}

impl<S: Store + Send + Sync + 'static> HostServiceSource for HostServices<S> {
    fn provided(&self) -> BTreeSet<HostServiceDeclaration> {
        let mut set = self.inference.provided();
        set.extend(self.operations.provided());
        set
    }

    fn services_for(&self, extension: &ExtensionId) -> Result<HostServiceSet, HostError> {
        let mut set = self.inference.services_for(extension)?;
        set.merge(self.operations.services_for(extension)?);
        Ok(set)
    }

    fn services_for_manifest(
        &self,
        manifest: &ExtensionManifest,
    ) -> Result<HostServiceSet, HostError> {
        let mut set = self.inference.services_for(manifest.id())?;
        set.merge(self.operations.services_for_manifest(manifest)?);
        Ok(set)
    }
}
