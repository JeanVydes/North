//! Typed embedded work. Type erasure ends at the existing dispatch queue.

use super::retained::BehaviorRequest;
use super::{ParentScope, Supervised, SupervisionError, Supervisor, Work};
use crate::{Admission, ExecutionId, Outcome, Owner, Store};
use futures_util::{FutureExt, future::BoxFuture};
use std::{future::Future, panic::AssertUnwindSafe};
use tokio::sync::oneshot;
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};

pub(super) type Deliver = Box<dyn FnOnce() + Send>;
pub(super) enum Terminal {
    Outcome(Outcome),
    Retained(crate::EncodedResult),
}

pub(super) type Body = Box<
    dyn FnOnce(ExecutionId, CancellationToken) -> BoxFuture<'static, (Terminal, Option<Deliver>)>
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
/// With an explicit retained request, the consuming codec fills its authorized
/// buffer once. This mode promises no duplicate receiver. The default is transient:
/// only its fresh caller receives a process-local channel for one inline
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
    request: impl Into<BehaviorRequest<R>>,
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
    admit(supervisor, owner, request, bind, CancellationPolicy::Drop).await
}

/// Admit a behavior whose future must settle after cancellation.
///
/// This uses the same admission and result delivery as [`admit_behavior`].
/// The trusted body must observe cancellation and eventually return.
/// An uncooperative body retains its capacity and delays shutdown.
///
/// # Errors
/// Returns the same admission errors as [`admit_behavior`].
pub async fn admit_settling_behavior<S, B, F, E, R>(
    supervisor: &Supervisor<S>,
    owner: &Owner,
    request: impl Into<BehaviorRequest<R>>,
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
    admit(supervisor, owner, request, bind, CancellationPolicy::Settle).await
}

enum CancellationPolicy {
    Drop,
    Settle,
}

async fn admit<S, B, F, E, R>(
    supervisor: &Supervisor<S>,
    owner: &Owner,
    request: impl Into<BehaviorRequest<R>>,
    bind: B,
    cancellation: CancellationPolicy,
) -> Supervised<(Admission, Option<oneshot::Receiver<R>>), S::Error>
where
    S: Store + Send + Sync + 'static,
    B: FnOnce(ExecutionId, WaitForCancellationFutureOwned, ParentScope<'_, S>) -> Result<F, E>
        + Send
        + 'static,
    F: Future<Output = R> + Send + 'static,
    R: Send + 'static,
{
    let BehaviorRequest {
        submission: request,
        encode,
    } = request.into();
    if request.retention().is_some() != encode.is_some() {
        return Err(SupervisionError::Unsupported);
    }
    let policy = request.retention().cloned();
    let source = supervisor.clone();
    let session = request.session().cloned();
    supervisor.shared.authorize(owner)?;
    if request.retention().is_some() {
        source
            .shared
            .store
            .check_result_support()
            .map_err(super::store_error)?;
    }
    if encode.is_none() && size_of::<R>() > 256 {
        return Err(SupervisionError::Limits);
    }
    let (sender, receiver) = if encode.is_some() {
        (None, None)
    } else {
        let (send, recv) = oneshot::channel();
        (Some(send), Some(recv))
    };
    let body: Body = Box::new(move |id, token| {
        Box::pin(async move {
            let backing = match policy {
                Some(policy) => {
                    let mut bytes = Vec::new();
                    let max = policy.max_bytes().get();
                    if bytes.try_reserve_exact(max).is_err() {
                        return (Terminal::Outcome(Outcome::Failed), None);
                    }
                    bytes.resize(max, 0);
                    Some((policy, bytes.into_boxed_slice()))
                }
                None => None,
            };
            let children = token.child_token();
            let _lifetime = children.clone().drop_guard();
            let scope = ParentScope {
                supervisor: &source,
                session: session.as_ref(),
                stop: &children,
            };
            let Ok(future) = bind(id, token.clone().cancelled_owned(), scope) else {
                return (Terminal::Outcome(Outcome::Failed), None);
            };
            if token.is_cancelled() {
                return (Terminal::Outcome(Outcome::Cancelled), None);
            }
            // Cancelling a parent can wake a child and make the body ready in
            // the same poll. Never turn that interruption into a success.
            let mut future = std::pin::pin!(future);
            let value = tokio::select! {
                biased;
                () = token.cancelled() => {
                    match cancellation {
                        CancellationPolicy::Drop => {}
                        CancellationPolicy::Settle => drop(future.await),
                    }
                    return (Terminal::Outcome(Outcome::Indeterminate), None);
                }
                result = &mut future => result,
            };
            if token.is_cancelled() {
                return (Terminal::Outcome(Outcome::Indeterminate), None);
            }
            match (encode, backing, sender) {
                (Some(encode), Some((policy, mut bytes)), None) => {
                    let encoded = encode(value, &mut bytes)
                        .and_then(|used| crate::EncodedResult::finish(policy, bytes, used));
                    match encoded {
                        Some(result) => (Terminal::Retained(result), None),
                        None => (Terminal::Outcome(Outcome::Indeterminate), None),
                    }
                }
                (None, None, Some(send)) => {
                    let deliver: Deliver = Box::new(move || {
                        let _ = send.send(value);
                    });
                    (Terminal::Outcome(Outcome::Completed), Some(deliver))
                }
                _ => (Terminal::Outcome(Outcome::Indeterminate), None),
            }
        })
    });
    let admission = supervisor
        .enqueue(owner, request, Work::Behavior(body))
        .await?;
    let output = matches!(admission, Admission::Fresh(_))
        .then_some(receiver)
        .flatten();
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
