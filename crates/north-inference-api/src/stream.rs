//! Supervised streaming inference handle and partial failure recovery.

use crate::continuity::InferenceResult;
use crate::error::InferenceError;
use norte_core::{Accumulated, StreamEvent};
use north_runtime::ExecutionId;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::mpsc;
use tokio_util::sync::{CancellationToken, DropGuard};

/// Settled failure of a supervised streaming inference, including any valid
/// partial output and observed usage recovered before stopping.
#[derive(Debug)]
pub struct InferenceFailure {
    /// Typed failure category.
    pub error: InferenceError,
    /// Valid partial output and observed usage recovered before cancellation
    /// or stream failure, when any was observed.
    pub partial: Option<Box<Accumulated>>,
}

type OutcomeFuture =
    Pin<Box<dyn Future<Output = Result<InferenceResult, InferenceFailure>> + Send>>;

/// One supervised streaming inference handle.
///
/// Live events arrive on a bounded channel so a slow consumer never blocks
/// host supervision. Dropping the handle requests cancellation of this call;
/// call [`Self::cancel`] to signal cancellation while awaiting [`Self::finish`]
/// for settled terminal state and recovered partial usage.
pub struct InferenceStream {
    execution: ExecutionId,
    events: mpsc::Receiver<StreamEvent>,
    dropped_events: Arc<AtomicBool>,
    outcome: OutcomeFuture,
    cancel: CancellationToken,
    revoked: CancellationToken,
    cancel_on_drop: DropGuard,
}

impl InferenceStream {
    /// Constructs a streaming handle from its bounded event receiver,
    /// cancellation token, revocation authority token, and terminal settlement
    /// future.
    #[must_use]
    pub fn new<F>(
        execution: ExecutionId,
        events: mpsc::Receiver<StreamEvent>,
        dropped_events: Arc<AtomicBool>,
        cancel: CancellationToken,
        revoked: CancellationToken,
        outcome: F,
    ) -> Self
    where
        F: Future<Output = Result<InferenceResult, InferenceFailure>> + Send + 'static,
    {
        let cancel_on_drop = cancel.clone().drop_guard();
        Self {
            execution,
            events,
            dropped_events,
            outcome: Box::pin(outcome),
            cancel,
            revoked,
            cancel_on_drop,
        }
    }

    /// Host execution identity assigned at admission.
    #[must_use]
    pub fn execution(&self) -> &ExecutionId {
        &self.execution
    }

    /// Receives the next bounded native stream event, or `None` once the live
    /// stream closes or authority is revoked.
    ///
    /// Revocation is enforced at delivery time: events already buffered in the
    /// channel prior to revocation are closed and never disclosed.
    pub async fn next_event(&mut self) -> Option<StreamEvent> {
        if self.revoked.is_cancelled() {
            self.events.close();
            return None;
        }
        tokio::select! {
            biased;
            () = self.revoked.cancelled() => {
                self.events.close();
                None
            }
            event = self.events.recv() => {
                if self.revoked.is_cancelled() {
                    self.events.close();
                    return None;
                }
                event
            }
        }
    }

    /// Whether live events were dropped because the bounded buffer filled.
    #[must_use]
    pub fn had_event_gap(&self) -> bool {
        self.dropped_events.load(Ordering::Relaxed)
    }

    /// Requests cancellation of this inference call without dropping the
    /// handle, so [`Self::finish`] can still await settled partial usage.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Awaits the settled terminal outcome after host capacity release.
    ///
    /// # Errors
    /// Returns [`InferenceFailure`] carrying the typed error and any valid
    /// partial output and observed usage recovered before stopping.
    pub async fn finish(self) -> Result<InferenceResult, InferenceFailure> {
        let Self {
            outcome,
            cancel_on_drop,
            ..
        } = self;
        let result = outcome.await;
        drop(cancel_on_drop);
        result
    }
}
