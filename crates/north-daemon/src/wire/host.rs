//! Adapt validated protocol requests to the one authenticated runtime owner.

use super::WireError;
use crate::supervisor::{SupervisionError, Supervisor};
use north_runtime::{self as domain, Fingerprint, Owner, Prompt, RequestKey, Submission};
use raep_ports::{
    AgentDiscovery, ExecutionControl, InteractionAccess, InvocationContext, ResourceAccess,
    RuntimeError, RuntimeFuture, SessionAccess,
};
use raep_types::{
    AgentDescriptor, AgentId, ContentPart, ExecutionId, InteractionAnswer, InteractionId, Message,
    Principal, ResourceRef, ResourceResult, SessionId, SubjectId,
};
use sha2::{Digest, Sha256};
use std::{
    fmt::Write,
    sync::atomic::{AtomicBool, Ordering},
};

/// One bearer, one configured scope, one authenticated principal; no tenant aliases.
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

// Host scopes keys by owner. Frame IDs, connection IDs and rotating credentials
// are not semantic identity. Lengths avoid ambiguity even for opaque Unicode IDs.
fn identity(
    ctx: &InvocationContext,
    binding: &[u8; 32],
) -> Result<(RequestKey, Fingerprint), RuntimeError> {
    let (kind, resource) = match ctx.key().resource() {
        ResourceRef::Agent(id) => ("request.attach:create:agent", id.as_str()),
        ResourceRef::Session(id) => ("request.submit:session", id.as_str()),
        _ => return Err(RuntimeError::InvalidIdentifier),
    };
    let mut digest = Sha256::new();
    for s in ["north:raep:2", kind, resource, ctx.invocation().as_str()] {
        let len = u64::try_from(s.len()).map_err(|_| RuntimeError::InvalidIdentifier)?;
        digest.update(len.to_be_bytes());
        digest.update(s.as_bytes());
    }
    let request = RequestKey::new(format!("{:x}", digest.finalize()))
        .map_err(|_| RuntimeError::InvalidIdentifier)?;
    // A binding change must conflict on the *same* Submit key, not create
    // another intent. An Attach/Create is independent of provider selection.
    if matches!(ctx.key().resource(), ResourceRef::Session(_)) {
        let digest = Sha256::new()
            .chain_update(b"north:submit:v1")
            .chain_update(binding)
            .chain_update(ctx.fingerprint().as_bytes())
            .finalize();
        return Ok((
            request,
            Fingerprint::new(format!("{digest:x}")).map_err(|_| RuntimeError::InvalidIdentifier)?,
        ));
    }
    let mut fingerprint = String::with_capacity(64);
    for byte in ctx.fingerprint().as_bytes() {
        write!(fingerprint, "{byte:02x}").map_err(|_| RuntimeError::InvalidIdentifier)?;
    }
    Ok((
        request,
        Fingerprint::new(fingerprint).map_err(|_| RuntimeError::InvalidIdentifier)?,
    ))
}

impl AgentDiscovery for Host {
    fn discover<'a>(&'a self, principal: &'a Principal) -> RuntimeFuture<'a, Vec<AgentDescriptor>> {
        Box::pin(async move {
            self.check(principal)?;
            Ok(vec![AgentDescriptor {
                id: self.agent.clone(),
                name: "North".into(),
                description: Some("Single text inference".into()),
                resources: vec![],
            }])
        })
    }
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
