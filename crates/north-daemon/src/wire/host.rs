//! Adapt validated protocol requests to the one authenticated runtime owner.

mod keys;
#[cfg(test)]
mod tests;

use super::{OperationGate, WireError};
use keys::{identity, submission};
use norte::{Model, ModelRequest, StreamLimits};
use north_runtime::supervisor::{BoundModel, SupervisionError, Supervisor};
use north_runtime::{self as domain, Owner, Store};
use raep_ports::{
    AgentDiscovery, ExecutionControl, InteractionAccess, InvocationContext, ResourceAccess,
    RuntimeError, RuntimeFuture, SessionAccess,
};
use raep_types::{
    AgentDescriptor, AgentId, ContentPart, ExecutionId, InteractionAnswer, InteractionId, Message,
    Principal, ResourceRef, ResourceResult, SessionId, SubjectId,
};
use std::sync::Arc;
use tokio_util::task::task_tracker::TaskTrackerToken;

/// One bearer, one configured scope, one authenticated principal; no tenant aliases.
pub(crate) struct Host<S: Store> {
    pub(super) principal: Principal,
    pub(super) agent: AgentId,
    owner: Owner,
    supervisor: Supervisor<S>,
    model: BoundModel,
    pub(super) gate: Arc<OperationGate>,
    binding_fingerprint: [u8; 32],
}

impl<S: Store> Host<S> {
    pub(crate) fn new(
        owner: Owner,
        supervisor: Supervisor<S>,
        model: Arc<dyn Model>,
        binding_fingerprint: [u8; 32],
        gate: Arc<OperationGate>,
    ) -> Result<Self, WireError> {
        Ok(Self {
            principal: Principal {
                subject: SubjectId::new(owner.principal().as_str())
                    .map_err(|_| WireError::InvalidEndpoint)?,
                tenant: None,
            },
            agent: AgentId::new("north").map_err(|_| WireError::InvalidEndpoint)?,
            owner,
            supervisor,
            model: BoundModel::new(model, binding_fingerprint),
            gate,
            binding_fingerprint,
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
        E::Binding | E::Limits => RuntimeError::Unsupported,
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
impl<S: Store + Send + Sync + 'static> AgentDiscovery for Host<S> {
    fn discover<'a>(&'a self, principal: &'a Principal) -> RuntimeFuture<'a, Vec<AgentDescriptor>> {
        Box::pin(async move {
            let _operation = self.enter(principal)?;
            Ok(vec![AgentDescriptor {
                id: self.agent.clone(),
                name: "North".into(),
                description: Some("Single text inference".into()),
                resources: vec![],
            }])
        })
    }
}

impl<S: Store + Send + Sync + 'static> SessionAccess for Host<S> {
    fn create<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        agent: &'a AgentId,
    ) -> RuntimeFuture<'a, SessionId> {
        Box::pin(async move {
            let _operation = self.enter(ctx.principal())?;
            if agent != &self.agent || ctx.key().resource() != &ResourceRef::Agent(agent.clone()) {
                return Err(RuntimeError::NotFound);
            }
            let (key, fingerprint) = identity(ctx, &self.binding_fingerprint)?;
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

impl<S: Store + Send + Sync + 'static> ResourceAccess for Host<S> {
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
                _ => Ok(false),
            }
        })
    }

    fn resolve<'a>(
        &'a self,
        _: &'a Principal,
        _: &'a ResourceRef,
    ) -> RuntimeFuture<'a, ResourceResult> {
        Box::pin(async { Err(RuntimeError::Unsupported) })
    }
}

impl<S: Store + Send + Sync + 'static> ExecutionControl for Host<S> {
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
            let [ContentPart::Text(text)] = message.content.as_slice() else {
                return Err(RuntimeError::Unsupported);
            };
            if text.is_empty() || text.len() > 65_536 {
                return Err(RuntimeError::Unsupported);
            }
            let proposal = submission(ctx, session, &self.binding_fingerprint)?;
            let mut generation = ModelRequest::new(
                self.model.reference().clone(),
                vec![norte::Message::user(text.as_str())],
            );
            generation.limits = StreamLimits {
                max_part_bytes: 1024 * 1024,
                max_total_bytes: 1024 * 1024,
                max_parts: 1,
                max_continuity_bytes: 64 * 1024,
            };
            let id = self
                .supervisor
                .submit(&self.owner, proposal, self.model.clone(), generation)
                .await
                .map_err(|error| failure(&error))?;
            ExecutionId::new(id.as_str()).map_err(|_| RuntimeError::InvalidIdentifier)
        })
    }

    fn reconcile_submission<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        session: &'a SessionId,
    ) -> RuntimeFuture<'a, ExecutionId> {
        Box::pin(async move {
            let _operation = self.enter(ctx.principal())?;
            if ctx.key().resource() != &ResourceRef::Session(session.clone()) {
                return Err(RuntimeError::NotFound);
            }
            let proposal = submission(ctx, session, &self.binding_fingerprint)?;
            let request =
                self.model
                    .commitment(&proposal)
                    .map_err(|_| RuntimeError::OutcomeUnknown {
                        message: "receipt unavailable".into(),
                    })?;
            let Some(id) = self
                .supervisor
                .observations()
                .receipt(&self.owner, &request)
                .await
                .map_err(|error| failure(&error))?
            else {
                return Err(RuntimeError::OutcomeUnknown {
                    message: "receipt unavailable".into(),
                });
            };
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

impl<S: Store + Send + Sync + 'static> InteractionAccess for Host<S> {
    fn respond<'a>(
        &'a self,
        _: &'a InvocationContext,
        _: &'a SessionId,
        _: &'a InteractionId,
        _: InteractionAnswer,
    ) -> RuntimeFuture<'a, ()> {
        Box::pin(async { Err(RuntimeError::Unsupported) })
    }
}
