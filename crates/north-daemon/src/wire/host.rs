//! Adapt validated protocol requests to the one authenticated runtime owner.

mod control;
mod keys;
mod resources;
mod text;
pub(crate) use text::TextServices;

use super::{OperationGate, WireError};
use keys::identity;
use north_domain::{
    AgentWorkspaceScope, NorthAgent, NorthDomain, NorthResource, NorthSessionTarget,
};
use north_operation_api::{InvocationContext, ResourceRef};
use north_runtime::supervisor::{BoundModel, SupervisionError, Supervisor};
use north_runtime::{self as domain, Owner, SessionAgentBinding, SessionKind, Store};
use raep_ports::{AgentDiscovery, RuntimeError, RuntimeFuture, SessionAccess};
use raep_types::{ExecutionId, Principal, SessionId, SubjectId};
use std::sync::Arc;
use tokio_util::task::task_tracker::TaskTrackerToken;

/// One bearer, one configured scope, one authenticated principal; no tenant aliases.
pub(crate) struct Host<S: Store> {
    pub(super) principal: Principal,
    pub(super) text: Option<TextServices>,
    pub(super) agents: Arc<dyn north_agents::AgentRegistry>,
    pub(super) artifacts: Arc<super::ArtifactStore>,
    owner: Owner,
    supervisor: Supervisor<S>,
    pub(super) gate: Arc<OperationGate>,
}

impl<S: Store> Host<S> {
    pub(crate) fn new(
        owner: Owner,
        supervisor: Supervisor<S>,
        text: Option<TextServices>,
        agents: Arc<dyn north_agents::AgentRegistry>,
        artifacts: Arc<super::ArtifactStore>,
        gate: Arc<OperationGate>,
    ) -> Result<Self, WireError> {
        Ok(Self {
            principal: Principal {
                subject: SubjectId::new(owner.principal().as_str())
                    .map_err(|_| WireError::InvalidEndpoint)?,
                tenant: None,
            },
            text,
            agents,
            artifacts,
            owner,
            supervisor,
            gate,
        })
    }

    fn enter(&self, principal: &Principal) -> Result<TaskTrackerToken, RuntimeError> {
        if principal != &self.principal {
            return Err(RuntimeError::NotFound);
        }
        self.gate.enter()
    }
}

pub(super) fn failure<E: std::fmt::Display>(error: &SupervisionError<E>) -> RuntimeError {
    use SupervisionError as E;
    match error {
        E::Missing => RuntimeError::NotFound,
        E::Cancelled => RuntimeError::Failed {
            message: "execution was cancelled".into(),
            retryable: false,
        },
        E::Binding | E::Limits | E::Unsupported => RuntimeError::Unsupported,
        E::Conflict => RuntimeError::Conflict {
            reason: "request conflicts with current state".into(),
        },
        E::Retired => RuntimeError::Conflict {
            reason: "admission generation retired".into(),
        },
        E::Closed => {
            eprintln!("northd: supervision error kind=closed");
            RuntimeError::Failed {
                message: "admission unavailable: shutting down".into(),
                retryable: false,
            }
        }
        E::Limit => {
            eprintln!("northd: supervision error kind=capacity_limit");
            RuntimeError::Failed {
                message: "admission unavailable: capacity exhausted".into(),
                retryable: true,
            }
        }
        E::CancellationLimit => RuntimeError::Failed {
            message: "cancellation was not accepted: capacity exhausted".into(),
            retryable: false,
        },
        E::CancellationClosed => RuntimeError::Failed {
            message: "cancellation was not accepted: shutting down".into(),
            retryable: false,
        },
        E::Corrupt => {
            eprintln!("northd: supervision error kind=corrupt");
            RuntimeError::OutcomeUnknown {
                message: "state could not be confirmed".into(),
            }
        }
        E::Store(inner) => {
            eprintln!("northd: supervision error kind=store detail={inner}");
            RuntimeError::OutcomeUnknown {
                message: "state could not be confirmed".into(),
            }
        }
        E::Unknown
        | E::Task(_)
        | E::Inference(_)
        | E::ObservationLimit
        | E::IncompleteInference => {
            eprintln!("northd: supervision error kind=indeterminate");
            RuntimeError::OutcomeUnknown {
                message: "state could not be confirmed".into(),
            }
        }
    }
}

fn session_id(id: &SessionId) -> Result<domain::SessionId, RuntimeError> {
    domain::SessionId::new(id.as_str()).map_err(|_| RuntimeError::InvalidIdentifier)
}

pub(super) fn execution_id(id: &ExecutionId) -> Result<domain::ExecutionId, RuntimeError> {
    domain::ExecutionId::new(id.as_str()).map_err(|_| RuntimeError::InvalidIdentifier)
}

impl<S: Store + Send + Sync + 'static> AgentDiscovery<NorthDomain> for Host<S> {
    fn discover<'a>(
        &'a self,
        principal: &'a Principal,
    ) -> RuntimeFuture<'a, Vec<raep_types::DomainAgentDescriptor<NorthDomain>>> {
        Box::pin(async move {
            let _operation = self.enter(principal)?;
            Ok(self
                .agents
                .list()
                .into_iter()
                .map(
                    |definition| raep_types::DomainAgentDescriptor::<NorthDomain> {
                        agent: NorthAgent {
                            id: definition.id.clone(),
                            name: definition.name.as_str().to_owned(),
                            description: definition
                                .description
                                .as_ref()
                                .map(|description| description.as_str().to_owned()),
                        },
                        resources: Vec::new(),
                    },
                )
                .collect())
        })
    }
}

impl<S: Store + Send + Sync + 'static> SessionAccess<NorthDomain> for Host<S> {
    fn create<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        target: &'a NorthSessionTarget,
    ) -> RuntimeFuture<'a, SessionId> {
        Box::pin(async move {
            let _operation = self.enter(ctx.principal())?;
            let (kind, policy) = match target {
                NorthSessionTarget::Agent(agent) => {
                    if self.agents.get(agent).is_none()
                        || ctx.key().resource()
                            != &ResourceRef::Domain(NorthResource::Agent(agent.clone()))
                    {
                        return Err(RuntimeError::NotFound);
                    }
                    (
                        SessionKind::Agent,
                        Some(SessionAgentBinding::Fixed(agent.as_str().to_owned())),
                    )
                }
                NorthSessionTarget::AgentWorkspace(scope) => {
                    if ctx.key().resource() != &ResourceRef::Server {
                        return Err(RuntimeError::NotFound);
                    }
                    let binding = match scope {
                        AgentWorkspaceScope::AllowList(allowed) => {
                            if allowed.is_empty()
                                || allowed.iter().any(|id| self.agents.get(id).is_none())
                            {
                                return Err(RuntimeError::NotFound);
                            }
                            SessionAgentBinding::WorkspaceAllowList(
                                allowed.iter().map(|id| id.as_str().to_owned()).collect(),
                            )
                        }
                        AgentWorkspaceScope::AllAuthorized => {
                            SessionAgentBinding::WorkspaceAllAuthorized
                        }
                    };
                    binding
                        .validate()
                        .map_err(|_| RuntimeError::InvalidIdentifier)?;
                    (SessionKind::AgentWorkspace, Some(binding))
                }
                NorthSessionTarget::Service => {
                    if ctx.key().resource() != &ResourceRef::Server {
                        return Err(RuntimeError::NotFound);
                    }
                    (SessionKind::Service, None)
                }
                NorthSessionTarget::Extension(extension) => {
                    if ctx.key().resource() != &ResourceRef::Extension(extension.clone()) {
                        return Err(RuntimeError::NotFound);
                    }
                    (SessionKind::Extension, None)
                }
            };
            // Creating any session is independent of the stock text service's
            // installed bindings. A binding is consulted only when Submit
            // actually selects an inference binding, and it is bound into the
            // Submit request identity there.
            let (key, fingerprint) = identity(ctx, None)?;
            let fingerprint = kind
                .bind(&fingerprint)
                .map_err(|_| RuntimeError::InvalidIdentifier)?;
            let proposed = session_id(&SessionId::generate())?;
            let id = self
                .supervisor
                .create(&self.owner, &key, &fingerprint, &proposed, policy.as_ref())
                .await
                .map_err(|error| failure(&error))?;
            SessionId::new(id.as_str()).map_err(|_| RuntimeError::InvalidIdentifier)
        })
    }

    fn exists<'a>(
        &'a self,
        principal: &'a Principal,
        session: &'a SessionId,
    ) -> RuntimeFuture<'a, bool> {
        Box::pin(async move {
            let _operation = self.enter(principal)?;
            self.supervisor
                .exists(&self.owner, &session_id(session)?)
                .await
                .map_err(|error| failure(&error))
        })
    }

    fn close<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        session: &'a SessionId,
    ) -> RuntimeFuture<'a, ()> {
        Box::pin(async move {
            let _operation = self.enter(ctx.principal())?;
            if ctx.key().resource() != &ResourceRef::Session(session.clone()) {
                return Err(RuntimeError::NotFound);
            }
            self.supervisor
                .close(&self.owner, &session_id(session)?)
                .await
                .map_err(|error| failure(&error))?;
            self.artifacts.release_session(ctx.principal(), session);
            Ok(())
        })
    }
}

#[cfg(test)]
#[path = "../../tests/private/host_access.rs"]
mod access_tests;
#[cfg(test)]
#[path = "../../tests/private/submit.rs"]
mod tests;
