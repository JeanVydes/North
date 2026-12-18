//! Adapt validated protocol requests to the one authenticated runtime owner.

mod keys;

use super::{OperationGate, WireError};
use keys::identity;
use norte::{ModelRequest, StreamLimits};
use north_runtime::supervisor::{BoundModel, SupervisionError, Supervisor};
use north_runtime::{self as domain, Owner, Store, Submission};
use raep_ports::{
    AgentDiscovery, ExecutionControl, InteractionAccess, InvocationContext, ResourceAccess,
    RuntimeError, RuntimeFuture, SessionAccess,
};
use raep_types::{
    AgentDescriptor, AgentId, ContentPart, ExecutionId, InteractionAnswer, InteractionId, Message,
    Principal, ResourceRef, ResourceResult, SessionId, SubjectId,
};
use serde::Deserialize as _;
use std::{collections::BTreeMap, sync::Arc};
use tokio_util::task::task_tracker::TaskTrackerToken;

/// Installed text bindings: one agent descriptor, one default alias and the
/// rest selectable per execution through the inference selection part.
pub(crate) struct TextServices {
    pub(super) descriptor: AgentDescriptor,
    pub(super) default: String,
    pub(super) bindings: BTreeMap<String, BoundModel>,
}

impl TextServices {
    pub(crate) fn new(
        descriptor: AgentDescriptor,
        default: String,
        bindings: BTreeMap<String, BoundModel>,
    ) -> Self {
        Self {
            descriptor,
            default,
            bindings,
        }
    }

    /// The installed binding for an explicit selection, or the default one.
    fn model(&self, selected: Option<&str>) -> Result<&BoundModel, RuntimeError> {
        self.bindings
            .get(selected.unwrap_or(&self.default))
            .ok_or(RuntimeError::NotFound)
    }
}

/// One bearer, one configured scope, one authenticated principal; no tenant aliases.
pub(crate) struct Host<S: Store> {
    pub(super) principal: Principal,
    pub(super) text: Option<TextServices>,
    owner: Owner,
    supervisor: Supervisor<S>,
    pub(super) gate: Arc<OperationGate>,
}

impl<S: Store> Host<S> {
    pub(crate) fn new(
        owner: Owner,
        supervisor: Supervisor<S>,
        text: Option<TextServices>,
        gate: Arc<OperationGate>,
    ) -> Result<Self, WireError> {
        Ok(Self {
            principal: Principal {
                subject: SubjectId::new(owner.principal().as_str())
                    .map_err(|_| WireError::InvalidEndpoint)?,
                tenant: None,
            },
            text,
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

/// One text prompt and at most one inference selection, read from the generic
/// operation content. Anything else is not a request this host serves.
fn inference_content(content: &[ContentPart]) -> Result<(String, Option<String>), RuntimeError> {
    let mut prompt = None;
    let mut selected = None;
    for part in content {
        match part {
            ContentPart::Text(value) if prompt.is_none() => prompt = Some(value.clone()),
            ContentPart::Extension(extension)
                if extension.name.as_str() == super::selection::EXTENSION =>
            {
                if selected.is_some() {
                    return Err(RuntimeError::Unsupported);
                }
                let choice = super::selection::Selection::deserialize(extension.payload.clone())
                    .map_err(|_| RuntimeError::Unsupported)?;
                if choice.binding.is_empty() {
                    return Err(RuntimeError::Unsupported);
                }
                selected = Some(choice.binding);
            }
            _ => return Err(RuntimeError::Unsupported),
        }
    }
    let prompt = prompt.ok_or(RuntimeError::Unsupported)?;
    if prompt.is_empty() || prompt.len() > 65_536 {
        return Err(RuntimeError::Unsupported);
    }
    Ok((prompt, selected))
}

pub(super) fn failure<E>(error: &SupervisionError<E>) -> RuntimeError {
    use SupervisionError as E;
    match error {
        E::Missing => RuntimeError::NotFound,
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

impl<S: Store + Send + Sync + 'static> AgentDiscovery for Host<S> {
    fn discover<'a>(&'a self, principal: &'a Principal) -> RuntimeFuture<'a, Vec<AgentDescriptor>> {
        Box::pin(async move {
            let _operation = self.enter(principal)?;
            Ok(self
                .text
                .iter()
                .map(|text| text.descriptor.clone())
                .collect())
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
            let text = self.text.as_ref().ok_or(RuntimeError::NotFound)?;
            if agent != &text.descriptor.id
                || ctx.key().resource() != &ResourceRef::Agent(agent.clone())
            {
                return Err(RuntimeError::NotFound);
            }
            let (key, fingerprint) = identity(ctx, &text.model(None)?.deployment())?;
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
            let text = self.text.as_ref().ok_or(RuntimeError::Unsupported)?;
            let (prompt, selected) = inference_content(message.content.as_slice())?;
            let model = text.model(selected.as_deref())?;
            let (key, fingerprint) = identity(ctx, &model.deployment())?;
            let proposal = Submission::new(
                Some(session_id(session)?),
                key,
                fingerprint,
                execution_id(&ExecutionId::generate())?,
            );
            let mut generation = ModelRequest::new(
                model.reference().clone(),
                vec![norte::Message::user(prompt)],
            );
            generation.limits = StreamLimits {
                max_part_bytes: 1024 * 1024,
                max_total_bytes: 1024 * 1024,
                max_parts: 1,
                max_continuity_bytes: 64 * 1024,
            };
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
