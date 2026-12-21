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
    Admission, Behavior, InvocationView, OperationContract, OperationContractId,
    OperationContributor, OperationError, OperationRegistrar, OperationSource, RuntimeError,
    ScopeCheck,
};
use north_runtime::supervisor::{Supervisor, admit_behavior};
use north_runtime::{
    Admission as RuntimeAdmission, ExecutionId, Fingerprint, Owner, RequestKey, SessionId, Store,
    Submission,
};
use raep_ports::BoxFuture;
use raep_server::OperationRegistry;
use sha2::{Digest, Sha256};
use std::any::Any;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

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
        let behavior = Behavior::new(Arc::new(Admit {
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
            reserved: BTreeSet::from([HostServiceDeclaration::new::<OperationContract>()
                .map_err(|_| CompositionError::InvalidContractId)?]),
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
        let mut state = self.state.lock().map_err(|_| OperationError::Unavailable)?;
        if state.failed || state.sources.len() >= 16 {
            return Err(OperationError::Unavailable);
        }
        let registry = state.registry.as_mut().ok_or(OperationError::Unavailable)?;
        let previous: BTreeSet<_> = registry
            .descriptors()
            .map(|entry| entry.id.clone())
            .collect();
        let result = {
            let mut registrar = OperationRegistrar::new(registry, self.behavior.clone());
            source.register(&mut registrar)
        };
        let installed: Vec<_> = registry
            .descriptors()
            .filter(|entry| !previous.contains(&entry.id))
            .map(|entry| entry.id.clone())
            .collect();
        let id = installed.first().cloned();
        let authorized = id.as_ref().is_some_and(|id| {
            self.manifest
                .provides()
                .iter()
                .any(|(service, declaration)| {
                    service.as_str() == id.name.as_str()
                        && declaration.version().to_string() == id.version.as_str()
                })
        });
        if result.is_err() || !authorized || installed.len() != 1 {
            state.failed = true;
            return result.and(Err(OperationError::Unauthorized));
        }
        let id = id.ok_or(OperationError::Unauthorized)?;
        state.sources.push((self.manifest.id().clone(), id, source));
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

/// Runtime admission bound to one daemon supervisor and owner.
struct Admit<S: Store> {
    supervisor: Supervisor<S>,
    owner: Owner,
}

impl<S: Store + Send + Sync + 'static> Admission for Admit<S> {
    fn admit(
        &self,
        invocation: InvocationView,
        cancellation: CancellationToken,
        work: BoxFuture<'static, Box<dyn Any + Send>>,
    ) -> BoxFuture<'static, Result<Box<dyn Any + Send>, RuntimeError>> {
        let supervisor = self.supervisor.clone();
        let owner = self.owner.clone();
        Box::pin(async move {
            if invocation.principal().tenant.is_some()
                || invocation.principal().subject.as_str() != owner.principal().as_str()
            {
                return Err(RuntimeError::Denied {
                    reason: "operation principal is not the host owner".to_owned(),
                });
            }
            let session = match invocation.resource() {
                north_operation_api::ResourceRef::Session(id) => {
                    Some(SessionId::new(id.as_str()).map_err(|_| RuntimeError::InvalidIdentifier)?)
                }
                north_operation_api::ResourceRef::Server => None,
                _ => return Err(RuntimeError::InvalidIdentifier),
            };
            if let Some(session) = &session
                && !supervisor
                    .exists(&owner, session)
                    .await
                    .map_err(|_| RuntimeError::NotFound)?
            {
                return Err(RuntimeError::NotFound);
            }
            let submission = submission(&invocation, session)?;
            let (admission, receiver) = admit_behavior(
                &supervisor,
                &owner,
                submission,
                move |_id, stopped, _scope| {
                    let cancellation = cancellation.clone();
                    Ok::<_, std::convert::Infallible>(async move {
                        let mut work = std::pin::pin!(work);
                        tokio::select! {
                            biased;
                            () = stopped => {
                                cancellation.cancel();
                                drop(work.await);
                                None
                            }
                            value = &mut work => Some(value),
                        }
                    })
                },
            )
            .await
            .map_err(|error| RuntimeError::Failed {
                message: bounded(&format!("behavior admission failed: {error}")),
                retryable: false,
            })?;
            match admission {
                RuntimeAdmission::Fresh(_) => {}
                RuntimeAdmission::Replay(_) => {
                    return Err(RuntimeError::OutcomeUnknown {
                        message: "the invocation was already admitted and its transient result is not recoverable".to_owned(),
                    });
                }
            }
            let Some(receiver) = receiver else {
                return Err(RuntimeError::OutcomeUnknown {
                    message: "no result channel was reserved".to_owned(),
                });
            };
            match receiver.await {
                Ok(Some(value)) => Ok(value),
                Ok(None) => Err(RuntimeError::Failed {
                    message: "the admitted behavior was cancelled".to_owned(),
                    retryable: false,
                }),
                Err(_) => Err(RuntimeError::OutcomeUnknown {
                    message: "the admitted behavior did not deliver a result".to_owned(),
                }),
            }
        })
    }
}

/// Stable runtime identity for one RAEP invocation.
///
/// The key is scoped by the owner and derived from the caller's invocation
/// identity; the fingerprint commits the request semantics RAEP validated.
fn submission(
    invocation: &InvocationView,
    session: Option<SessionId>,
) -> Result<Submission, RuntimeError> {
    let key = digest(&[
        b"north/host/operation/key/v1",
        invocation.invocation().as_str().as_bytes(),
    ]);
    let fingerprint = digest(&[
        b"north/host/operation/fingerprint/v1",
        invocation.invocation().as_str().as_bytes(),
        invocation.fingerprint(),
    ]);
    let execution = digest(&[
        b"north/host/operation/execution/v1",
        invocation.invocation().as_str().as_bytes(),
    ]);
    let key = RequestKey::new(key).map_err(|_| RuntimeError::InvalidIdentifier)?;
    let fingerprint = Fingerprint::new(fingerprint).map_err(|_| RuntimeError::InvalidIdentifier)?;
    let execution = ExecutionId::new(execution).map_err(|_| RuntimeError::InvalidIdentifier)?;
    Ok(Submission::new(session, key, fingerprint, execution))
}

fn digest(fields: &[&[u8]]) -> String {
    let mut hash = Sha256::new();
    for field in fields {
        hash.update(u64::try_from(field.len()).unwrap_or(u64::MAX).to_be_bytes());
        hash.update(field);
    }
    format!("{:x}", hash.finalize())
}

fn bounded(text: &str) -> String {
    let safe: String = text.chars().filter(|c| !c.is_control()).take(256).collect();
    if safe.is_empty() {
        "behavior admission failed".to_owned()
    } else {
        safe
    }
}
