//! Isolated Memory-only experiment. Not installed by the daemon.
//! Trusted consumers must bind distinct request keys and fingerprints for each
//! behavior and inference. No persistence or cross-process recovery of results.
use super::{
    Shared, Submit, Supervised, SupervisionError, Supervisor, Work, execution, store_error,
};
use crate::{ExecutionId, Outcome, Owner, State, Store, Submission};
use futures_util::{FutureExt, future::BoxFuture};
use norte_core::ModelRequest;
use std::{panic::AssertUnwindSafe, sync::Arc, time::Duration};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// Explicit opt-in by a volatile adapter only. The Memory implementation has
/// a hard ceiling of 128 combined execution records, no eviction and no recovery
/// across instances. This experiment cannot be enabled for the SQL adapter by
/// an embedding host. Not a stable runtime contract.
pub trait VolatileProbe: Store {}

/// A small, bounded, consumer-computed result, not a protocol contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    /// Value computed by the consumer, not by the inference driver.
    pub score: u16,
}

pub(super) struct Link {
    pub(super) stop: CancellationToken,
    // Signal only after a fresh child leaves the active set and returns its permit.
    pub(super) release: oneshot::Sender<()>,
}

type Drain = Option<oneshot::Receiver<()>>;
pub(super) type Body =
    Box<dyn FnOnce(CancellationToken) -> BoxFuture<'static, Option<Report>> + Send>;

/// Borrowed permission for one sequential inference at a time, not supervisor access.
pub struct Inference<S: Store> {
    runtime: Supervisor<S>,
    owner: Owner,
    stop: CancellationToken,
    drain: Drain,
    last: Option<ExecutionId>,
}

impl<S: Store + Send + Sync + 'static> Inference<S> {
    /// Submit an independently identified inference and read its committed outcome.
    /// A replay does not transfer ownership or cancellation authority.
    ///
    /// # Errors
    /// Reports admission, ownership or settlement failure. Dropping this future
    /// mid-call prevents further submissions until the enclosing behavior ends.
    pub async fn infer(
        &mut self,
        request: Submission,
        generation: ModelRequest,
    ) -> Supervised<Outcome, S::Error> {
        if self.stop.is_cancelled() || self.drain.is_some() {
            return Err(SupervisionError::Closed);
        }
        self.last = None;
        let (release, drain) = oneshot::channel();
        self.drain = Some(drain);
        let link = Link {
            stop: self.stop.clone(),
            release,
        };
        let admission = self
            .runtime
            .generate(&self.owner, request, generation, Some(link))
            .await;
        let fresh = self.wait().await;
        let id = admission?;
        let snapshot = self
            .runtime
            .shared
            .store
            .snapshot(&self.owner, &id)
            .await
            .map_err(store_error)?;
        match snapshot.state() {
            State::Terminal(outcome) => {
                if fresh {
                    self.last = Some(id);
                }
                Ok(outcome)
            }
            _ => Err(SupervisionError::Conflict),
        }
    }

    /// Read committed native events for the last freshly owned inference.
    /// The next attempt clears this scope. A replay grants no read access.
    ///
    /// # Errors
    /// Reports missing ownership, invalid cursors and store failures.
    pub async fn next(
        &self,
        cursor: crate::Cursor,
    ) -> Supervised<Option<(crate::Cursor, crate::Observation)>, S::Error> {
        let id = self.last.as_ref().ok_or(SupervisionError::Missing)?;
        self.runtime
            .observations()
            .next(&self.owner, id, cursor)
            .await
    }

    async fn wait(&mut self) -> bool {
        let Some(receiver) = &mut self.drain else {
            return false;
        };
        let fresh = receiver.await.is_ok();
        self.drain = None;
        fresh
    }
}

/// Admit one volatile behavior in the existing dispatcher. Use only with a
/// bounded Memory store (128 executions) and a cooperative, authorized consumer.
/// The consumer must not spawn independent work. At most two behaviors run concurrently.
/// Full capacity rejects new work without evicting results. A cancellation is
/// acknowledged separately from completion: after Start we cannot assume the
/// consumer or its child avoided effects, so interrupted work is indeterminate.
///
/// # Errors
/// Reports visibility, admission or saturation failures.
pub async fn admit<S, F>(
    runtime: &Supervisor<S>,
    owner: &Owner,
    request: Submission,
    consumer: F,
) -> Supervised<ExecutionId, S::Error>
where
    S: VolatileProbe + Send + Sync + 'static,
    F: for<'a> FnOnce(&'a mut Inference<S>) -> BoxFuture<'a, Option<Report>> + Send + 'static,
{
    runtime.shared.authorize(owner)?;
    let lease = Arc::clone(&runtime.shared.behavior_slot)
        .try_acquire_owned()
        .map_err(|_| SupervisionError::Limit)?;
    let host = runtime.clone();
    let scope = owner.clone();
    let body: Body = Box::new(move |stop| {
        Box::pin(async move {
            let mut inference = Inference {
                runtime: host,
                owner: scope,
                stop: stop.child_token(),
                drain: None,
                last: None,
            };
            let task = AssertUnwindSafe(async { consumer(&mut inference).await }).catch_unwind();
            let report = tokio::select! {
                biased;
                () = stop.cancelled() => None,
                value = tokio::time::timeout(Duration::from_secs(120), task) => value.ok().and_then(Result::ok).flatten(),
            };
            inference.stop.cancel();
            let abandoned = inference.drain.is_some();
            inference.wait().await;
            if abandoned { None } else { report }
        })
    });
    let (reply, receipt) = oneshot::channel();
    runtime
        .enqueue(
            Submit {
                owner: owner.clone(),
                request,
                work: Work::Behavior(body),
                child: None,
                lease,
                reply,
            },
            receipt,
        )
        .await
}

pub(super) async fn run<S: Store + Send + Sync + 'static>(
    shared: &Arc<Shared<S>>,
    owner: &Owner,
    id: &ExecutionId,
    body: Body,
    stop: &CancellationToken,
) -> Supervised<(), S::Error> {
    if !execution::begin(shared, owner, id, stop).await? {
        return Ok(());
    }
    let outcome = if let Some(report) = body(stop.clone()).await {
        let mut results = shared
            .results
            .lock()
            .map_err(|_| SupervisionError::Unknown)?;
        if results.len() < 128 {
            results.insert(id.clone(), report);
            Outcome::Completed
        } else {
            Outcome::Indeterminate
        }
    } else {
        Outcome::Indeterminate
    };
    execution::settle(shared, owner, id, outcome).await
}

/// Read a result only after successful settlement and within the authenticated scope.
/// The host must check current read grants separately.
///
/// # Errors
/// Reports scope and storage failures.
pub async fn result<S: Store + Send + Sync + 'static>(
    reader: &super::ObservationReader<S>,
    owner: &Owner,
    id: &ExecutionId,
) -> Supervised<Option<Report>, S::Error> {
    reader.shared.authorize(owner)?;
    if reader
        .shared
        .store
        .snapshot(owner, id)
        .await
        .map_err(store_error)?
        .state()
        != State::Terminal(Outcome::Completed)
    {
        return Ok(None);
    }
    Ok(reader
        .shared
        .results
        .lock()
        .map_err(|_| SupervisionError::Unknown)?
        .get(id)
        .copied())
}
