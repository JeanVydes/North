//! A host-bound, non-cloneable generation capability for one admitted behavior.
use super::{BoundModel, Supervised, SupervisionError, Supervisor};
use crate::{Admission, ExecutionId, SessionId, Store, Submission};
use norte_core::{Accumulated, ModelRequest};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

pub(super) struct Link {
    pub(super) stop: CancellationToken,
    revoked: CancellationToken,
    pub(super) output: oneshot::Sender<Accumulated>,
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
            output,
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
        let value = received.await.map_err(|_| SupervisionError::Unknown)?;
        self.check()?;
        Ok((id, value))
    }
}

/// Borrowed only during fresh binding. Carries the parent's scope and
/// lifetime, not a model, registry, or administrative access. The trusted
/// host supplies policy and passes only the resulting narrow grant onward.
pub struct ParentScope<'a, S: Store> {
    pub(super) supervisor: &'a Supervisor<S>,
    pub(super) session: Option<&'a SessionId>,
    pub(super) stop: &'a CancellationToken,
    pub(super) policy: Option<&'a crate::RetentionPolicy>,
    pub(super) retention: &'a std::cell::OnceCell<oneshot::Receiver<crate::EncodedResult>>,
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

impl<S: Store + crate::RetainedResultStore> ParentScope<'_, S> {
    /// Bind one writer for the result policy already reserved at admission.
    /// Staging does not settle, disclose, or grant permission to read.
    ///
    /// # Errors
    /// Rejects a missing admission policy or a second writer.
    pub fn retain_result(&self) -> Supervised<super::ResultSender, <S as Store>::Error> {
        let policy = self.policy.ok_or(SupervisionError::Binding)?;
        let (sender, receiver) = oneshot::channel();
        self.retention
            .set(receiver)
            .map_err(|_| SupervisionError::Conflict)?;
        Ok(super::ResultSender {
            sender,
            contract: policy.contract().clone(),
            max_encoded_bytes: policy.max_encoded_bytes(),
        })
    }
}
