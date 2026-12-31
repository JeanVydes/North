//! RAEP execution and interaction controls for the stock host.

use super::keys::identity;
use super::text::submit_message;
use super::{Host, execution_id, failure, session_id};
use norte::{Message, ModelRequest};
use north_domain::{NorthDomain, NorthInteractionAnswer};
use north_operation_api::{InvocationContext, ResourceRef, RuntimeError};
use north_runtime::supervisor::SupervisionError;
use north_runtime::{SessionKind, Store, Submission};
use raep_ports::{ExecutionControl, InteractionAccess, RuntimeFuture};
use raep_types::{ExecutionId, InteractionId, SessionId};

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
            let (mut submitted, selected) = submit_message(&message)?;
            self.artifacts
                .resolve_message_blobs(ctx.principal(), session, &mut submitted)?;
            let model = text.model(selected.as_ref())?;
            let (key, fingerprint) = identity(ctx, Some(&model.deployment()))?;
            let proposal = Submission::new(
                Some(bound_session),
                key,
                fingerprint,
                execution_id(&ExecutionId::generate())?,
            )
            .with_observation_ack();
            let mut generation = ModelRequest::new(model.reference().clone(), vec![submitted]);
            // Stream bounds are the Norte SDK's canonical defaults, so a
            // multi-part answer (reasoning, text, tool calls, media) is
            // admitted exactly as the SDK admits it.
            generation.limits = norte::StreamLimits::default();
            model
                .capabilities()
                .check_request(model.reference(), &generation)
                .map_err(|_| RuntimeError::Unsupported)?;
            model
                .capabilities()
                .validate_request(&generation)
                .map_err(|_| RuntimeError::Unsupported)?;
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
