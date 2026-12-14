//! Adapt validated protocol requests to the one authenticated runtime owner.

mod keys;

use super::WireError;
use crate::supervisor::{SupervisionError, Supervisor};
pub(crate) use keys::identity;
use north_runtime::{self as domain, Owner, Prompt, Submission};
use raep_ports::{
    ExecutionControl, InteractionAccess, InvocationContext, ResourceAccess, RuntimeError,
    RuntimeFuture, SessionAccess,
};
use raep_types::{
    AgentId, ContentPart, ExecutionId, InteractionAnswer, InteractionId, Message, Principal,
    ResourceRef, ResourceResult, SessionId, SubjectId,
};
use std::sync::atomic::{AtomicBool, Ordering};

/// One execution owner and configured scope. Discovery is separate from ownership.
pub(crate) struct Host {
    pub(super) principal: Principal,
    pub(super) agent: AgentId,
    pub(super) owner: Owner,
    pub(super) supervisor: Supervisor,
    stopping: AtomicBool,
    binding_fingerprint: [u8; 32],
}

impl Host {
    pub(crate) fn new(
        owner: Owner,
        supervisor: Supervisor,
        binding_fingerprint: [u8; 32],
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
            stopping: AtomicBool::new(false),
            binding_fingerprint,
        })
    }

    fn prepare_text(
        &self,
        ctx: &InvocationContext,
        session: &SessionId,
        message: &Message,
    ) -> Result<(Submission, Prompt), RuntimeError> {
        self.check(ctx.principal())?;
        if ctx.key().resource() != &ResourceRef::Session(session.clone()) {
            return Err(RuntimeError::NotFound);
        }
        let [ContentPart::Text(text)] = message.content.as_slice() else {
            return Err(RuntimeError::Unsupported);
        };
        let prompt = Prompt::new(text.as_str()).map_err(|_| RuntimeError::Unsupported)?;
        let (key, fingerprint) = identity(ctx, &self.binding_fingerprint)?;
        let proposal = Submission::new(
            Some(session_id(session)?),
            key,
            fingerprint,
            execution_id(&ExecutionId::generate())?,
        );
        Ok((proposal, prompt))
    }

    pub(super) fn stop_admission(&self) {
        self.stopping.store(true, Ordering::Release);
    }

    pub(super) fn accepting(&self) -> bool {
        !self.stopping.load(Ordering::Acquire)
    }

    pub(super) fn check(&self, principal: &Principal) -> Result<(), RuntimeError> {
        if self.accepting() && principal == &self.principal {
            Ok(())
        } else {
            Err(RuntimeError::NotFound)
        }
    }
}

pub(super) fn failure(error: &SupervisionError) -> RuntimeError {
    use SupervisionError as E;
    match error {
        E::Missing => RuntimeError::NotFound,
        #[cfg(test)]
        E::SealedNoStart => RuntimeError::Conflict {
            reason: "submission excluded before start".into(),
        },
        E::Conflict => RuntimeError::Conflict {
            reason: "request conflicts with current state".into(),
        },
        E::Closed | E::Limit => RuntimeError::Failed {
            message: "admission unavailable".into(),
            retryable: false,
        },
        E::Corrupt | E::Unknown | E::Store(_) | E::Task(_) => RuntimeError::OutcomeUnknown {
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

impl SessionAccess for Host {
    fn create<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        agent: &'a AgentId,
    ) -> RuntimeFuture<'a, SessionId> {
        Box::pin(async move {
            self.check(ctx.principal())?;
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
            self.check(principal)?;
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
            #[cfg(test)]
            if self.supervisor.is_guarded() {
                return Err(RuntimeError::Unsupported);
            }
            self.check(ctx.principal())?;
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

impl ResourceAccess for Host {
    fn belongs_to<'a>(
        &'a self,
        principal: &'a Principal,
        session: &'a SessionId,
        resource: &'a ResourceRef,
    ) -> RuntimeFuture<'a, bool> {
        Box::pin(async move {
            self.check(principal)?;
            match resource {
                ResourceRef::Execution(id) => self
                    .supervisor
                    .belongs_to_session(&self.owner, &execution_id(id)?, &session_id(session)?)
                    .await
                    .map_err(|error| failure(&error)),
                ResourceRef::Session(id) if id == session => self.exists(principal, session).await,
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

impl ExecutionControl for Host {
    fn submit<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        session: &'a SessionId,
        message: Message,
    ) -> RuntimeFuture<'a, ExecutionId> {
        Box::pin(async move {
            let prepared = self.prepare_text(ctx, session, &message);
            #[cfg(test)]
            if self.supervisor.is_guarded() {
                // Only committed proof of exclusion may settle a rejection.
                let unknown = || failure(&SupervisionError::Unknown);
                let (proposal, prompt) = prepared.map_err(|_| unknown())?;
                let id = self
                    .supervisor
                    .submit_guarded(&self.owner, proposal, prompt, ctx, self.binding_fingerprint)
                    .await
                    .map_err(|e| match e {
                        SupervisionError::SealedNoStart => failure(&e),
                        _ => unknown(),
                    })?;
                return ExecutionId::new(id.as_str()).map_err(|_| unknown());
            }
            let (proposal, prompt) = prepared?;
            let id = self
                .supervisor
                .submit(&self.owner, proposal, prompt)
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
            self.check(ctx.principal())?;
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

impl InteractionAccess for Host {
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
