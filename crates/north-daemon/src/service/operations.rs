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
    OperationRegistrar, OperationRegistry, OperationSource, ScopeCheck, SessionBinding,
    SessionBindingContract,
};
use north_runtime::supervisor::Supervisor;
use north_runtime::{Owner, Store};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

#[path = "operations/admission.rs"]
mod admission;

/// Maximum number of operation contributions (one `contribute` call
/// per source) a single daemon composition may accept. Sized for the
/// full productive composition (standard domains plus every optional
/// extension), not for an arbitrary subset.
pub(crate) const MAX_OPERATION_SOURCES: usize = 64;
/// Maximum number of operations in the composed registry. The
/// registry is constructed with exactly this capacity, so the budget
/// has one owner and one enforcement point.
pub(crate) const MAX_OPERATIONS: usize = 256;
/// Maximum generated schema bytes accepted for one operation.
pub(crate) const MAX_OPERATION_SCHEMA_BYTES: usize = 256 * 1024;
/// Maximum serialized operation input/output payload bytes. Aligned
/// with the transport frame bound (1 MiB in the stock server profile)
/// so the registry never rejects what the carrier can legally carry,
/// and never admits what the carrier cannot.
pub(crate) const MAX_OPERATION_PAYLOAD_BYTES: usize = 1024 * 1024;

/// Host services reserved by the operation contribution capability.
///
/// # Errors
/// Returns a composition error only if the canonical contract constants are invalid.
pub(super) fn reserved_declarations() -> Result<BTreeSet<HostServiceDeclaration>, CompositionError>
{
    Ok(BTreeSet::from([
        HostServiceDeclaration::new::<OperationContract>()
            .map_err(|_| CompositionError::InvalidContractId)?,
        HostServiceDeclaration::new::<SessionBindingContract>()
            .map_err(|_| CompositionError::InvalidContractId)?,
    ]))
}

/// Registry entries installed by extensions in one daemon instance.
struct OperationState {
    registry: Option<OperationRegistry>,
    sources: Vec<(ExtensionId, OperationContractId, Arc<dyn OperationSource>)>,
    contributions: usize,
    failed: bool,
}

/// Host-owned operation capability for one daemon instance.
pub(crate) struct OperationServices<S: Store> {
    state: Arc<Mutex<OperationState>>,
    behavior: Behavior,
    supervisor: Supervisor<S>,
    owner: Owner,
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
        retention: crate::retention::RetentionLimits,
    ) -> Result<Self, CompositionError> {
        let behavior = Behavior::new(Arc::new(admission::Admit {
            supervisor: supervisor.clone(),
            owner: owner.clone(),
            revoked: revoked.clone(),
            retention,
        }));
        Ok(Self {
            state: Arc::new(Mutex::new(OperationState {
                registry: Some(registry),
                sources: Vec::new(),
                contributions: 0,
                failed: false,
            })),
            behavior,
            supervisor: supervisor.clone(),
            owner: owner.clone(),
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
        set.provide::<SessionBindingContract>(Arc::new(SessionBindingService {
            supervisor: self.supervisor.clone(),
            owner: self.owner.clone(),
        }))?;
        Ok(set)
    }
}

struct SessionBindingService<S: Store> {
    supervisor: Supervisor<S>,
    owner: Owner,
}

#[async_trait::async_trait]
impl<S: Store + Send + Sync + 'static> SessionBinding for SessionBindingService<S> {
    async fn agent_for_session(
        &self,
        _principal: &raep_types::Principal,
        session: &raep_types::SessionId,
    ) -> Result<Option<String>, north_operation_api::RuntimeError> {
        let id = north_runtime::SessionId::new(session.as_str())
            .map_err(|_| north_operation_api::RuntimeError::InvalidIdentifier)?;
        self.supervisor
            .session_agent(&self.owner, &id)
            .await
            .map_err(|error| match error {
                north_runtime::supervisor::SupervisionError::Missing => {
                    north_operation_api::RuntimeError::NotFound
                }
                north_runtime::supervisor::SupervisionError::Unsupported => {
                    north_operation_api::RuntimeError::Unsupported
                }
                _ => north_operation_api::RuntimeError::Failed {
                    message: "session lookup failed".to_owned(),
                    retryable: false,
                },
            })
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
            if state.failed || state.contributions >= MAX_OPERATION_SOURCES {
                return Err(OperationError::Unavailable);
            }
            state.registry.take().ok_or(OperationError::Unavailable)?
        };
        let previous: BTreeSet<_> = registry
            .descriptors()
            .map(|entry| entry.id.clone())
            .collect();
        let previous_count = previous.len();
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
        // A contribution registers one or more operations. Provenance
        // is the contributing extension recorded below, authorized by
        // the composition graph requiring this capability; remote
        // operations are not services and are never required to appear
        // in the manifest's service declarations.
        let within_budget = previous_count
            .checked_add(installed.len())
            .is_some_and(|total| total <= MAX_OPERATIONS);
        let mut state = self.state.lock().map_err(|_| OperationError::Unavailable)?;
        if result.is_err()
            || failed
            || installed.is_empty()
            || !within_budget
            || self.revoked.is_cancelled()
        {
            state.failed = true;
            return result.and(Err(OperationError::Unauthorized));
        }
        state.contributions = state.contributions.saturating_add(1);
        for id in installed {
            state
                .sources
                .push((self.manifest.id().clone(), id, Arc::clone(&source)));
        }
        state.registry = Some(registry);
        Ok(())
    }
}

/// Inference and operation host services of one daemon instance.
pub(crate) struct HostServices<S: Store> {
    pub(crate) inference: InferenceServices<S>,
    pub(crate) operations: OperationServices<S>,
    pub(crate) agents: std::sync::Arc<dyn north_agents::AgentRegistry>,
}

impl<S: Store + Send + Sync + 'static> HostServiceSource for HostServices<S> {
    fn provided(&self) -> BTreeSet<HostServiceDeclaration> {
        let mut set = self.inference.provided();
        set.extend(self.operations.provided());
        if let Ok(declaration) = HostServiceDeclaration::new::<north_agents::AgentsContract>() {
            set.insert(declaration);
        }
        set
    }

    fn services_for(&self, extension: &ExtensionId) -> Result<HostServiceSet, HostError> {
        let mut set = self.inference.services_for(extension)?;
        set.merge(self.operations.services_for(extension)?);
        set.provide::<north_agents::AgentsContract>(std::sync::Arc::clone(&self.agents))?;
        Ok(set)
    }

    fn services_for_manifest(
        &self,
        manifest: &ExtensionManifest,
    ) -> Result<HostServiceSet, HostError> {
        let mut set = self.inference.services_for(manifest.id())?;
        set.merge(self.operations.services_for_manifest(manifest)?);
        set.provide::<north_agents::AgentsContract>(std::sync::Arc::clone(&self.agents))?;
        Ok(set)
    }
}
