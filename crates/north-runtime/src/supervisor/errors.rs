//! Typed supervision failures shared by supervisor operations.

use crate::StoreError;
use std::fmt;
use thiserror::Error;
use tokio::task::JoinError;

/// Supervisor failures distinguish unavailable state from unknown outcomes.
/// Formatting redacts sources. Inspect sources only within the trusted host.
#[derive(Error)]
pub enum SupervisionError<E> {
    /// Retention is unsupported by this execution kind or configured store.
    #[error("unsupported retention")]
    Unsupported,
    /// Execution or session is missing or outside the authorized owner.
    #[error("missing or invisible resource")]
    Missing,
    /// The request or transition conflicts with current state.
    #[error("conflicting precondition")]
    Conflict,
    /// The requested admission generation has already been retired.
    #[error("admission generation retired")]
    Retired,
    /// The generation names a model other than the configured SDK binding.
    #[error("inference binding mismatch")]
    Binding,
    /// The requested stream or inline result exceeds the supervisor envelope.
    #[error("stream or inline result exceeds the supported bounds")]
    Limits,
    /// Admission or persistence capacity is exhausted.
    #[error("admission capacity exhausted")]
    Limit,
    /// A native observation exceeded storage bounds. The worker reports
    /// this only after the indeterminate terminal transition commits.
    #[error("inference observation capacity exhausted")]
    ObservationLimit,
    /// Stored state failed integrity checks.
    #[error("state failed integrity checks")]
    Corrupt,
    /// The execution was cancelled.
    #[error("inference was cancelled")]
    Cancelled,
    /// The supervisor no longer accepts queued submissions.
    #[error("the supervisor is closed")]
    Closed,
    /// The cancellation task was not registered because its capacity is exhausted.
    #[error("cancellation capacity exhausted before registration")]
    CancellationLimit,
    /// The cancellation task was not registered because shutdown closed its gate.
    #[error("cancellation unavailable during shutdown")]
    CancellationClosed,
    /// The outcome cannot be confirmed; do not assume no effect.
    #[error("the outcome is indeterminate")]
    Unknown,
    /// The adapter reported an operational failure with a typed cause.
    #[error("storage unavailable")]
    Store(#[source] E),
    /// The SDK reported an inference failure with a typed cause.
    #[error("inference failed")]
    Inference(#[source] norte_core::Error),
    /// The stream ended without its required native Finish event.
    #[error("inference stream ended without a finish")]
    IncompleteInference,
    /// A supervised task failed to complete.
    #[error("supervised task failed")]
    Task(#[from] JoinError),
}

impl<E> fmt::Debug for SupervisionError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

pub(super) fn store_error<E: std::error::Error + Send + Sync + 'static>(
    source: StoreError<E>,
) -> SupervisionError<E> {
    match source {
        StoreError::Unsupported => SupervisionError::Unsupported,
        StoreError::Missing => SupervisionError::Missing,
        StoreError::Conflict => SupervisionError::Conflict,
        StoreError::Retired => SupervisionError::Retired,
        StoreError::Limit => SupervisionError::Limit,
        StoreError::Corrupt => SupervisionError::Corrupt,
        StoreError::Backend(source) => SupervisionError::Store(source),
    }
}
