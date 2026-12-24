//! Adapt validated protocol requests to the one authenticated runtime owner.

mod keys;
mod text;
pub(crate) use text::TextServices;
use text::submit_message;

use super::{OperationGate, WireError};
use keys::identity;
use norte::{Message, ModelRequest};
use north_domain::{
    NorthAgent, NorthDomain, NorthInteractionAnswer, NorthResource, NorthSessionTarget,
};
use north_operation_api::{InvocationContext, ResourceRef};
use north_runtime::supervisor::{BoundModel, SupervisionError, Supervisor};
use north_runtime::{self as domain, Owner, SessionKind, Store, Submission};
use raep_ports::{
    AgentDiscovery, ExecutionControl, InteractionAccess, ResourceAccess, RuntimeError,
    RuntimeFuture, SessionAccess,
};
use raep_types::{ExecutionId, InteractionId, Principal, ResourceResult, SessionId, SubjectId};
use std::{collections::BTreeMap, sync::Arc};
use tokio_util::task::task_tracker::TaskTrackerToken;

/// One bearer, one configured scope, one authenticated principal; no tenant aliases.
pub(crate) struct Host<S: Store> {
    pub(super) principal: Principal,
    pub(super) text: Option<TextServices>,
    pub(super) agents: Arc<dyn north_agents::AgentRegistry>,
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

pub(super) fn failure<E>(error: &SupervisionError<E>) -> RuntimeError {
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
        E::Closed | E::Limit => RuntimeError::Failed {
            message: "admission unavailable".into(),
            retryable: false,
        },
        E::CancellationLimit => RuntimeError::Failed {
            message: "cancellation was not accepted: capacity exhausted".into(),
            retryable: false,
        },
        E::CancellationClosed => RuntimeError::Failed {
            message: "cancellation was not accepted: shutting down".into(),
            retryable: false,
        },
        E::Corrupt
        | E::Unknown
        | E::Store(_)
        | E::Task(_)
        | E::Inference(_)
        | E::ObservationLimit
        | E::IncompleteInference => RuntimeError::OutcomeUnknown {
            message: "state could not be confirmed".into(),
        },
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
            let kind = match target {
                NorthSessionTarget::Agent(agent) => {
                    if self.agents.get(agent).is_none()
                        || ctx.key().resource()
                            != &ResourceRef::Domain(NorthResource::Agent(agent.clone()))
                    {
                        return Err(RuntimeError::NotFound);
                    }
                    SessionKind::Agent
                }
                NorthSessionTarget::Service => {
                    if ctx.key().resource() != &ResourceRef::Server {
                        return Err(RuntimeError::NotFound);
                    }
                    SessionKind::Service
                }
                NorthSessionTarget::Extension(extension) => {
                    if ctx.key().resource() != &ResourceRef::Extension(extension.clone()) {
                        return Err(RuntimeError::NotFound);
                    }
                    SessionKind::Extension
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
                .create(&self.owner, &key, &fingerprint, &proposed)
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
                .map_err(|error| failure(&error))
        })
    }
}

impl<S: Store + Send + Sync + 'static> ResourceAccess<NorthDomain> for Host<S> {
    fn belongs_to<'a>(
        &'a self,
        principal: &'a Principal,
        session: &'a SessionId,
        resource: &'a ResourceRef,
    ) -> RuntimeFuture<'a, bool> {
        Box::pin(async move {
            let _operation = self.enter(principal)?;
            match resource {
                ResourceRef::Execution(id) => self
                    .supervisor
                    .belongs_to_session(&self.owner, &execution_id(id)?, &session_id(session)?)
                    .await
                    .map_err(|error| failure(&error)),
                ResourceRef::Session(id) if id == session => self
                    .supervisor
                    .exists(&self.owner, &session_id(session)?)
                    .await
                    .map_err(|error| failure(&error)),
                // North hosts no registry of extension-owned resources and
                // cannot prove that a particular extension resource belongs to
                // this session. Extension operations are addressed through
                // their session resource and exact operation contract, where
                // the extension handler authorizes its own domain resource.
                // Claiming membership merely because the session exists would
                // violate RAEP's proof contract.
                ResourceRef::Extension(_)
                | ResourceRef::Server
                | ResourceRef::Domain(_)
                | ResourceRef::Session(_) => Ok(false),
            }
        })
    }

    fn resolve<'a>(
        &'a self,
        _: &'a Principal,
        _: &'a ResourceRef,
    ) -> RuntimeFuture<'a, ResourceResult<NorthDomain>> {
        // The stock host serves no resource projection: discovery and
        // operations are its read surface. This is an explicit
        // unsupported, not a silent empty result.
        Box::pin(async { Err(RuntimeError::Unsupported) })
    }
}

impl<S: Store + Send + Sync + 'static> ExecutionControl<NorthDomain> for Host<S> {
    fn submit<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        session: &'a SessionId,
        message: Message,
    ) -> RuntimeFuture<'a, ExecutionId> {
        Box::pin(async move {
            let _operation = self.enter(ctx.principal())?;
            if ctx.key().resource() != &ResourceRef::Session(session.clone()) {
                return Err(RuntimeError::NotFound);
            }
            let text = self.text.as_ref().ok_or(RuntimeError::Unsupported)?;
            let bound_session = session_id(session)?;
            // Submit is the stock direct-inference primitive, not Agent Loop.
            // It may only run on a service session; an agent session must use
            // the Agent Loop operation so its definition, model and tools are
            // never silently ignored.
            match self
                .supervisor
                .session_kind(&self.owner, &bound_session)
                .await
            {
                Ok(Some(SessionKind::Service)) => {}
                Ok(Some(_)) | Err(SupervisionError::Unsupported) => {
                    return Err(RuntimeError::Unsupported);
                }
                Ok(None) => return Err(RuntimeError::NotFound),
                Err(error) => return Err(failure(&error)),
            }
            let (submitted, selected) = submit_message(&message)?;
            let model = text.model(selected.as_ref())?;
            let (key, fingerprint) = identity(ctx, Some(&model.deployment()))?;
            let proposal = Submission::new(
                Some(bound_session),
                key,
                fingerprint,
                execution_id(&ExecutionId::generate())?,
            );
            let mut generation = ModelRequest::new(model.reference().clone(), vec![submitted]);
            // Stream bounds are the Norte SDK's canonical defaults, so a
            // multi-part answer (reasoning, text, tool calls, media) is
            // admitted exactly as the SDK admits it.
            generation.limits = norte::StreamLimits::default();
            let id = self
                .supervisor
                .submit(&self.owner, proposal, model.clone(), generation)
                .await
                .map_err(|error| failure(&error))?;
            ExecutionId::new(id.as_str()).map_err(|_| RuntimeError::InvalidIdentifier)
        })
    }

    fn cancel<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        id: &'a ExecutionId,
    ) -> RuntimeFuture<'a, ()> {
        Box::pin(async move {
            let _operation = self.enter(ctx.principal())?;
            if ctx.key().resource() != &ResourceRef::Execution(id.clone()) {
                return Err(RuntimeError::NotFound);
            }
            self.supervisor
                .cancel(&self.owner, &execution_id(id)?)
                .await
                .map_err(|error| failure(&error))
        })
    }
}

impl<S: Store + Send + Sync + 'static> InteractionAccess<NorthDomain> for Host<S> {
    fn respond<'a>(
        &'a self,
        _: &'a InvocationContext,
        _: &'a SessionId,
        _: &'a InteractionId,
        _: NorthInteractionAnswer,
    ) -> RuntimeFuture<'a, ()> {
        Box::pin(async { Err(RuntimeError::Unsupported) })
    }
}

#[cfg(test)]
#[path = "../../tests/private/host_access.rs"]
mod access_tests;
#[cfg(test)]
#[path = "../../tests/private/submit.rs"]
mod tests;
