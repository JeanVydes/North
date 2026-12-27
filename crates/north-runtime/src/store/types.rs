//! Atomic admission receipt, store error categories, and startup recovery.

use std::num::NonZeroUsize;

use crate::{AdmissionGeneration, Change, ExecutionId, Owner, SessionId, Store};

/// Persisted per-session generation identity and rotation counters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionWatermark {
    /// Open session identifier.
    pub id: SessionId,
    /// Original idempotent creation key.
    pub key: crate::RequestKey,
    /// Generation in which the session was created (needed for exact replay).
    pub creation_generation: AdmissionGeneration,
    /// Lowest unretired generation accepted for this session.
    pub generation_floor: AdmissionGeneration,
    /// Highest generation holding live or tombstoned work for this session.
    pub highest_generation: AdmissionGeneration,
    /// Number of records/tombstones admitted in `highest_generation`.
    pub admissions_in_highest: usize,
    /// Retained bytes committed in `highest_generation`.
    pub retained_bytes_in_highest: usize,
    /// Elapsed wall-clock age in milliseconds since the earliest record in `highest_generation`.
    pub opened_age_ms: u64,
}

/// Persisted monotonic generation watermarks hydrated by the host coordinator.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GenerationWatermarks {
    /// Lowest unretired generation accepted across the entire owner scope.
    pub scope_floor: AdmissionGeneration,
    /// Lowest unretired generation accepted for closed or newly created sessions.
    pub closed_floor: AdmissionGeneration,
    /// Lowest unretired generation accepted for sessionless admissions.
    pub sessionless_floor: AdmissionGeneration,
    /// Highest recorded creation generation among sessions of this owner.
    pub highest_session_generation: AdmissionGeneration,
    /// Closed sessions belonging to `highest_session_generation`.
    pub closed_in_highest_session_generation: usize,
    /// Highest recorded generation among sessionless records of this owner.
    pub highest_sessionless_generation: AdmissionGeneration,
    /// Sessionless records/tombstones admitted in `highest_sessionless_generation`.
    pub sessionless_admissions_in_highest: usize,
    /// Sessionless retained bytes committed in `highest_sessionless_generation`.
    pub sessionless_retained_bytes_in_highest: usize,
    /// Elapsed wall-clock age in milliseconds since the earliest record in `highest_sessionless_generation`.
    pub sessionless_opened_age_ms: u64,
    /// Open sessions with their creation identity, floors, and rotation counters.
    pub sessions: Vec<SessionWatermark>,
    /// Executions whose observations have not yet been durably acknowledged by RAEP.
    pub unacknowledged_observations: Vec<(Option<SessionId>, ExecutionId, AdmissionGeneration)>,
}

/// Atomic receipt. Neither case alone permits external I/O.
#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub enum Admission {
    /// The supervisor may attempt the initial [`Change::Start`] CAS.
    Fresh(ExecutionId),
    /// Return this original identity without dispatching.
    Replay(ExecutionId),
}

/// Persistence failures retain the original backend error as a typed source.
#[derive(Debug, thiserror::Error)]
pub enum StoreError<E> {
    /// This store or profile does not implement the requested result guarantee.
    #[error("unsupported retention")]
    Unsupported,
    /// Record does not exist or is outside the caller's active scope.
    #[error("record unavailable")]
    Missing,
    /// Stale revision, illegal change or incompatible reuse of an identity.
    #[error("conflicting mutation")]
    Conflict,
    /// The requested admission generation has already been retired.
    #[error("admission generation retired")]
    Retired,
    /// The operation would exceed the work or storage envelope.
    #[error("capacity exceeded")]
    Limit,
    /// Untrustworthy stored data. Do not replay or silently repair it.
    #[error("incoherent stored record")]
    Corrupt,
    /// Failure of a specific adapter. The outcome of a write can be ambiguous.
    #[error("storage failure")]
    Backend(#[source] E),
}

/// Result of a scoped store operation with adapter-specific error source.
pub type Stored<T, E> = Result<T, StoreError<E>>;

/// Reconcile abandoned reservations under exclusive ownership before admission; never resend.
///
/// # Errors
/// Stops on the first failed CAS or inconsistent record. Each earlier CAS
/// remains committed; a subsequent exclusive startup revisits only pending work.
pub async fn recover<S: Store>(
    store: &S,
    owner: &Owner,
    bound: NonZeroUsize,
) -> Stored<(), S::Error> {
    let pending = store.pending(owner, bound).await?;
    if pending.len() > bound.get() {
        return Err(StoreError::Limit);
    }
    for (id, prior) in pending {
        store
            .change(owner, &id, prior.revision(), Change::Recover)
            .await?;
    }
    Ok(())
}
