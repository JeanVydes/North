//! A host-bound, non-cloneable generation capability for one admitted behavior.
use super::{Supervised, SupervisionError, Supervisor, behavior};
use crate::{Admission, ExecutionId, SessionId, Store, Submission};
use norte_core::{Accumulated, ModelRequest};
use tokio::sync::oneshot;
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};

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

type BindRequest<E> = Box<dyn FnMut(&ModelRequest) -> Supervised<Submission, E> + Send>;

/// Experimental authority to issue sequential calls in the parent's scope.
/// The consumer cannot supply an execution identifier or read existing work.
pub struct Inference<S: Store> {
    supervisor: Supervisor<S>,
    session: Option<SessionId>,
    stop: CancellationToken,
    revoked: CancellationToken,
    request: BindRequest<S::Error>,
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
        let request = (self.request)(&generation)?;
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
        let owner = &self.supervisor.shared.owner;
        let Admission::Fresh(id) = self
            .supervisor
            .generate(owner, request, generation, Some(link))
            .await?
        else {
            return Err(SupervisionError::Conflict);
        };
        let value = received.await.map_err(|_| SupervisionError::Unknown)?;
        self.check()?;
        Ok((id, value))
    }
}

/// Experimental variant of [`super::admit_behavior`] with host-bound inference.
/// The trusted host must authorize the parent and commit its full identity
/// as for ordinary behavior admission. For each child, `bind_request` checks
/// the allowed request, model and limits, binds a distinct request key and
/// exact effective input fingerprint, and supplies a candidate execution ID.
/// Both binding callbacks are bounded and effect-free.
///
/// Cancelling `revoked` denies future admissions and disclosures, not work
/// already authorized. Cancelling or exiting the parent stops its children.
/// The same supervisor drains child tasks; parent settlement is not a join.
/// The host must bound all owned allocations in the output (including error
/// payloads). The 256-byte inline limit does not measure indirect storage.
/// Only a fresh caller gets the single process-local, post-settlement result.
///
/// # Errors
/// Reports the same admission and persistence failures as [`super::admit_behavior`].
pub async fn admit_behavior_with_inference<S, B, F, E, R>(
    supervisor: &Supervisor<S>,
    owner: &crate::Owner,
    request: Submission,
    revoked: CancellationToken,
    bind_request: impl FnMut(&ModelRequest) -> Supervised<Submission, S::Error> + Send + 'static,
    bind: B,
) -> Supervised<(Admission, Option<oneshot::Receiver<R>>), S::Error>
where
    S: Store + Send + Sync + 'static,
    B: FnOnce(ExecutionId, WaitForCancellationFutureOwned, Inference<S>) -> Result<F, E>
        + Send
        + 'static,
    F: Future<Output = R> + Send + 'static,
    R: Send + 'static,
{
    let session = request.session().cloned();
    let source = supervisor.clone();
    behavior::admit(supervisor, owner, request, move |id, token| {
        let stop = token.child_token();
        let lifetime = stop.clone().drop_guard();
        let inference = Inference {
            supervisor: source,
            session,
            stop,
            revoked,
            request: Box::new(bind_request),
        };
        let future = bind(id, token.cancelled_owned(), inference)?;
        Ok::<_, E>(async move {
            let _guard = lifetime;
            future.await
        })
    })
    .await
}
