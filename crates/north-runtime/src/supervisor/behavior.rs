//! Typed embedded work. Type erasure ends at the existing dispatch queue.

use super::{ParentScope, Supervised, SupervisionError, Supervisor, Work};
use crate::{Admission, ExecutionId, Outcome, Owner, Store, Submission};
use futures_util::{FutureExt, future::BoxFuture};
use std::{future::Future, panic::AssertUnwindSafe};
use tokio::sync::oneshot;
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};

pub(super) type Deliver = Box<dyn FnOnce() + Send>;
pub(super) type Body = Box<
    dyn FnOnce(ExecutionId, CancellationToken) -> BoxFuture<'static, (Outcome, Option<Deliver>)>
        + Send,
>;

/// Admit a trusted host's typed behavior under the existing execution lifecycle.
///
/// **Experimental:** this embedding interface is not stable. The daemon
/// does not expose it. No public extension ABI or durable result is implied.
///
/// The host authorizes admission first. As for [`Supervisor::submit`], the host
/// must commit to the exact request in its fingerprint, including execution
/// kind, contribution, operation, version, inputs, effective binding and scope.
/// The store checks equality, not the correctness of this domain separation.
///
/// Only a fresh admission that reserves Start invokes `bind`. This synchronous,
/// bounded host step must not perform effects. It receives the assigned ID and
/// a read-only cancellation signal and a borrowed parent scope. Bind only the capabilities needed by the
/// returned future, checking current grants at each use. A binding error settles
/// Failed without running a body. Revoking a grant does not cancel the parent.
///
/// The body must cooperate with the executor, own no detached work and enforce
/// its own input, time and resource limits. Cancellation can drop a pending
/// future; interruption after a possible effect is indeterminate. A normal
/// return completes the computation, not necessarily an external effect.
///
/// Only the fresh caller receives a process-local channel for one inline
/// result of at most 256 bytes. The trusted host must bound all indirect
/// resources, including errors. This is not a heap bound. The value is sent
/// only after successful settlement and release of its behavior capacity.
/// Dropping the receiver does not cancel work. Disconnect, replay
/// or restart cannot recover this value. A closed channel is not a status;
/// read the committed observations independently.
///
/// # Errors
/// Reports incompatible result size, scope, capacity, admission or storage
/// failures. An unknown response does not authorize a second attempt.
pub async fn admit_behavior<S, B, F, E, R>(
    supervisor: &Supervisor<S>,
    owner: &Owner,
    request: Submission,
    bind: B,
) -> Supervised<(Admission, Option<oneshot::Receiver<R>>), S::Error>
where
    S: Store + Send + Sync + 'static,
    B: FnOnce(ExecutionId, WaitForCancellationFutureOwned, ParentScope<'_, S>) -> Result<F, E>
        + Send
        + 'static,
    F: Future<Output = R> + Send + 'static,
    R: Send + 'static,
{
    let source = supervisor.clone();
    let session = request.session().cloned();
    supervisor.shared.authorize(owner)?;
    if size_of::<R>() > 256 {
        return Err(SupervisionError::Limits);
    }
    let (sender, receiver) = oneshot::channel();
    let body: Body = Box::new(move |id, token| {
        Box::pin(async move {
            let children = token.child_token();
            let _lifetime = children.clone().drop_guard();
            let scope = ParentScope {
                supervisor: &source,
                session: session.as_ref(),
                stop: &children,
            };
            let Ok(future) = bind(id, token.clone().cancelled_owned(), scope) else {
                return (Outcome::Failed, None);
            };
            if token.is_cancelled() {
                return (Outcome::Cancelled, None);
            }
            // Cancelling a parent can wake a child and make the body ready in
            // the same poll. Never turn that interruption into a success.
            let value = tokio::select! {
                biased;
                () = token.cancelled() => return (Outcome::Indeterminate, None),
                result = future => result,
            };
            if token.is_cancelled() {
                return (Outcome::Indeterminate, None);
            }
            let send: Deliver = Box::new(move || {
                let _ = sender.send(value);
            });
            (Outcome::Completed, Some(send))
        })
    });
    let admission = supervisor
        .enqueue(owner, request, Work::Behavior(body))
        .await?;
    let output = matches!(admission, Admission::Fresh(_)).then_some(receiver);
    Ok((admission, output))
}

pub(super) async fn execute(
    body: Body,
    id: ExecutionId,
    stop: &CancellationToken,
) -> (Outcome, Option<Deliver>) {
    AssertUnwindSafe(async { body(id, stop.clone()).await })
        .catch_unwind()
        .await
        .unwrap_or((Outcome::Indeterminate, None))
}
