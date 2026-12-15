//! Typed embedded work. Type erasure ends at the existing dispatch queue.

use super::{ParentScope, Supervised, SupervisionError, Supervisor, Work};
use crate::{
    Admission, Change, EncodedResult, ExecutionId, Outcome, Owner, Snapshot, State, Store,
    Submission,
};
use futures_util::{FutureExt, future::BoxFuture};
use std::{cell::OnceCell, future::Future, panic::AssertUnwindSafe};
use tokio::sync::oneshot;
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};

pub(super) enum Terminal {
    Outcome(Outcome),
    Retained(EncodedResult),
}

impl Terminal {
    pub(super) fn change(&self, prior: &Snapshot) -> Change {
        match self {
            Self::Outcome(outcome) => Change::Settle(*outcome),
            Self::Retained(_) if prior.state() == State::Cancelling => {
                Change::Settle(Outcome::Indeterminate)
            }
            Self::Retained(result) => {
                if super::retained_result::now_unix_millis()
                    .is_some_and(|now| now < result.expires_at_unix_millis().get())
                {
                    Change::CompleteWithResult(result.clone())
                } else {
                    Change::Settle(Outcome::Failed)
                }
            }
        }
    }
}

pub(super) type Deliver = Box<dyn FnOnce() + Send>;
pub(super) type Body = Box<
    dyn FnOnce(ExecutionId, CancellationToken) -> BoxFuture<'static, (Terminal, Option<Deliver>)>
        + Send,
>;

/// Admit a trusted host's typed behavior under the existing execution lifecycle.
///
/// **Experimental:** this embedding interface is not stable. The daemon
/// does not expose it. A result persists only when the trusted host opts in
/// during binding and the backend supports atomic retained settlement.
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
/// resources, including errors. This is not a heap bound. The value is sent only after successful
/// settlement. Dropping the receiver does not cancel work. Disconnect, replay
/// or restart cannot recover this channel value. A closed channel is not a status;
/// read the committed observations independently. A definite retained-result
/// capacity rejection settles Indeterminate without delivering a value or
/// retrying the behavior; it does not establish the outcome of an effect.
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
            let retention = OnceCell::new();
            let scope = ParentScope {
                supervisor: &source,
                session: session.as_ref(),
                stop: &children,
                retention: &retention,
            };
            let Ok(future) = bind(id, token.clone().cancelled_owned(), scope) else {
                return (Terminal::Outcome(Outcome::Failed), None);
            };
            if token.is_cancelled() {
                return (Terminal::Outcome(Outcome::Cancelled), None);
            }
            // Cancelling a parent can wake a child and make the body ready in
            // the same poll. Never turn that interruption into a success.
            let value = tokio::select! {
                biased;
                () = token.cancelled() => return (Terminal::Outcome(Outcome::Indeterminate), None),
                result = future => result,
            };
            if token.is_cancelled() {
                return (Terminal::Outcome(Outcome::Indeterminate), None);
            }
            let Some(change) = completion(retention.into_inner()) else {
                return (Terminal::Outcome(Outcome::Failed), None);
            };
            let send: Deliver = Box::new(move || {
                let _ = sender.send(value);
            });
            (change, Some(send))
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
) -> (Terminal, Option<Deliver>) {
    AssertUnwindSafe(async { body(id, stop.clone()).await })
        .catch_unwind()
        .await
        .unwrap_or((Terminal::Outcome(Outcome::Indeterminate), None))
}

fn completion(slot: Option<oneshot::Receiver<EncodedResult>>) -> Option<Terminal> {
    let Some(mut slot) = slot else {
        return Some(Terminal::Outcome(Outcome::Completed));
    };
    let result = slot.try_recv().ok()?;
    Some(Terminal::Retained(result))
}
