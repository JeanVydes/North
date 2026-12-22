//! A host-bound, non-cloneable generation capability for one admitted behavior.
use super::failure::{GenerationFailure, GenerationOutcome};
use super::stream::{EventSink, OutcomeSink};
use super::{BoundModel, Supervised, SupervisionError, Supervisor};
use crate::{Admission, ExecutionId, Owner, SessionId, Store, Submission};
use norte_core::{Accumulated, ModelRequest};
use std::error::Error;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

pub(super) struct Link {
    pub(super) stop: CancellationToken,
    pub(super) revoked: CancellationToken,
    pub(super) events: Option<EventSink>,
    pub(super) output: OutcomeSink,
}

impl Link {
    pub(super) fn closed(&self) -> bool {
        self.stop.is_cancelled() || self.revoked.is_cancelled()
    }
}

type BindRequest<E> =
    Box<dyn FnMut(&ModelRequest) -> Supervised<(Submission, BoundModel), E> + Send>;

/// Experimental authority to issue sequential calls in the parent's scope.
/// The consumer cannot supply an execution identifier or read existing work.
pub struct Inference<S: Store> {
    supervisor: Supervisor<S>,
    session: Option<SessionId>,
    stop: CancellationToken,
    revoked: CancellationToken,
    request: BindRequest<S::Error>,
    prior_deployment: Option<[u8; 32]>,
}

impl<S: Store + Send + Sync + 'static> Inference<S> {
    fn check(&self) -> Supervised<(), S::Error> {
        if self.stop.is_cancelled() || self.revoked.is_cancelled() {
            return Err(SupervisionError::Missing);
        }
        Ok(())
    }

    /// Submit one fresh inference. Return the native SDK fold, including
    /// continuity, only after settlement and release of inference capacity.
    /// Dropping the pending call requests cancellation of just that child.
    ///
    /// # Errors
    /// Revoked or expired authority hides the result. Replay grants no read.
    /// A lost response, cancellation or failed settlement is not permission
    /// to repeat the effect. Consult the host's canonical observations.
    pub async fn infer(
        &mut self,
        generation: ModelRequest,
    ) -> Supervised<(ExecutionId, Accumulated), S::Error> {
        self.check()?;
        let (request, binding) = (self.request)(&generation)?;
        if request.session() != self.session.as_ref() {
            return Err(SupervisionError::Missing);
        }
        let (output, received) = oneshot::channel();
        let stop = self.stop.child_token();
        let _lifetime = stop.clone().drop_guard();
        let link = Link {
            stop,
            revoked: self.revoked.clone(),
            events: None,
            output: OutcomeSink::Settled(output),
        };
        let deployment = binding.deployment();
        let owner = &self.supervisor.shared.owner;
        let Admission::Fresh(id) = self
            .supervisor
            .generate(
                owner,
                request,
                binding,
                generation,
                Some(link),
                self.prior_deployment,
            )
            .await?
        else {
            return Err(SupervisionError::Conflict);
        };
        self.prior_deployment = Some(deployment);
        match received.await {
            Ok(Ok(value)) => {
                self.check()?;
                Ok((id, value))
            }
            Ok(Err(failure)) => Err(failure.into_supervision()),
            Err(_) => Err(SupervisionError::Unknown),
        }
    }
}

/// Borrowed only during fresh binding. Carries the parent's scope and
/// lifetime, not a model, registry, or administrative access. The trusted
/// host supplies policy and passes only the resulting narrow grant onward.
pub struct ParentScope<'a, S: Store> {
    pub(super) supervisor: &'a Supervisor<S>,
    pub(super) session: Option<&'a SessionId>,
    pub(super) stop: &'a CancellationToken,
}

impl<S: Store> ParentScope<'_, S> {
    /// Bind one independent sequential grant. Separate grants may run
    /// concurrently under the same parent and inference capacity. Each call
    /// must be authorized by the host callback, which commits its exact
    /// native request and selects a deployment compatible with its history.
    /// Revocation denies new admissions and disclosures without cancelling
    /// the behavior. Parent exit cancels children but does not join them.
    pub fn inference(
        &self,
        revoked: CancellationToken,
        request: impl FnMut(&ModelRequest) -> Supervised<(Submission, BoundModel), S::Error>
        + Send
        + 'static,
    ) -> Inference<S> {
        Inference {
            supervisor: self.supervisor.clone(),
            session: self.session.cloned(),
            stop: self.stop.clone(),
            revoked,
            request: Box::new(request),
            prior_deployment: None,
        }
    }
}

/// Trusted-host supervised generation with typed local delivery.
///
/// This is the narrowest interface over the existing generation path: one
/// submission becomes one execution record, and the receiver completes only
/// after committed settlement and capacity release. Dropping the returned
/// receiver does not cancel the execution; cancelling `stop` does.
///
/// # Errors
/// Reports incompatible bindings, invalid limits, authorization failures and
/// capacity exhaustion exactly as ordinary supervised generation does.
pub async fn generate_supervised<S: Store + Send + Sync + 'static>(
    supervisor: &Supervisor<S>,
    owner: &Owner,
    request: Submission,
    binding: BoundModel,
    generation: ModelRequest,
    stop: CancellationToken,
    revoked: CancellationToken,
) -> Supervised<(ExecutionId, oneshot::Receiver<GenerationOutcome>), S::Error> {
    let (output, received) = oneshot::channel();
    let link = Link {
        stop,
        revoked,
        events: None,
        output: OutcomeSink::Settled(output),
    };
    let admission = supervisor
        .generate(owner, request, binding, generation, Some(link), None)
        .await?;
    match admission {
        Admission::Fresh(id) | Admission::Replay(id) => Ok((id, received)),
    }
}

/// Delivers one settled outcome to its local caller.
///
/// The category of a failed generation is preserved instead of being
/// represented by a closed success channel.
pub(super) fn deliver<E: Error + Send + Sync + 'static>(
    link: Option<Link>,
    result: Result<Option<super::execution::Delivery>, SupervisionError<E>>,
    partial: Option<Accumulated>,
) -> Result<(), SupervisionError<E>> {
    match (link, result) {
        (_, Ok(Some(super::execution::Delivery::Behavior(send)))) => {
            send();
            Ok(())
        }
        (Some(child), Ok(Some(super::execution::Delivery::Inference(output)))) => {
            child.output.send(Ok(output), None);
            Ok(())
        }
        (Some(child), Ok(None)) => {
            child.output.send(
                Err(if child.stop.is_cancelled() {
                    GenerationFailure::Cancelled
                } else {
                    GenerationFailure::Unknown
                }),
                partial,
            );
            Ok(())
        }
        (Some(child), Err(error)) => {
            // A settled inference failure is this work's terminal outcome and
            // is delivered with its cause. Integrity, storage or consolidation
            // failures must still reach the supervisor, so the consumer gets
            // only a redacted category and the worker returns the original.
            if error.is_settled_inference_failure() {
                child
                    .output
                    .send(Err(GenerationFailure::from(error)), partial);
                Ok(())
            } else {
                child
                    .output
                    .send(Err(GenerationFailure::category(&error)), partial);
                Err(error)
            }
        }
        (None, Ok(Some(super::execution::Delivery::Inference(_)) | None)) => Ok(()),
        (None, Err(error)) => Err(error),
    }
}
