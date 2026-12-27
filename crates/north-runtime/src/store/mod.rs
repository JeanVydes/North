//! Owner-scoped atomic admission, observation and reconciliation.

mod types;

pub use types::{Admission, StoreError, Stored, recover};

use std::{error::Error, future::Future, num::NonZeroUsize};

use crate::{
    AdmissionGeneration, Change, Cursor, ExecutionId, Fingerprint, Observation, Owner, RequestKey,
    Revision, SessionId, SessionKind, Snapshot, Submission,
};

/// Authoritative execution store. Bind each call to the currently authorized
/// owner; a borrowed ID does not confer a grant. Adapters isolate blocking I/O
/// from the async caller. Dropping a polled mutation future does not prove
/// non-commit; retain resource ownership for work that can continue afterward.
/// Never run external effects in a transaction or expose this port to extensions.
///
/// A rejected mutation does not commit its requested transition; scope, preconditions and capacity are atomic.
/// A backend error does not prove non-commit. Reconcile without resending.
pub trait Store {
    /// Typed operational cause, never a formatted substitute.
    type Error: Error + Send + Sync + 'static;

    /// Check support for replay, reservation before Fresh and atomic settlement, not read authority.
    ///
    /// # Errors
    /// Defaults to [`StoreError::Unsupported`]; an override must propagate failures checking support.
    fn check_result_support(&self) -> Stored<(), Self::Error> {
        Err(StoreError::Unsupported)
    }

    /// Read only under a live grant for the exact scope, checking expiry at disclosure.
    /// This cannot authorize admission/cancellation or recall an already delivered copy.
    fn read_retained(
        &self,
        _scope: &crate::ResultReadScope,
    ) -> impl Future<Output = Stored<crate::RetainedStatus, Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Return the original open session on exact replay.
    ///
    /// # Errors
    /// Conflict on fingerprint mismatch, closed receipt or duplicate ID.
    fn create(
        &self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
    ) -> impl Future<Output = Stored<SessionId, Self::Error>> + Send;

    /// Create a session bound to an explicit admission generation or replay its exact receipt.
    ///
    /// # Errors
    /// Defaults to [`StoreError::Unsupported`]. Overrides reject retired generations
    /// with [`StoreError::Retired`] and conflicting receipts or duplicate IDs with
    /// [`StoreError::Conflict`].
    fn create_in_generation(
        &self,
        _owner: &Owner,
        _key: &RequestKey,
        _fingerprint: &Fingerprint,
        _session: &SessionId,
        _generation: AdmissionGeneration,
    ) -> impl Future<Output = Stored<SessionId, Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Create a session and record agent metadata as one coherent transition.
    ///
    /// # Errors
    /// Returns [`StoreError::Unsupported`] by default. Implementations that
    /// support agent sessions must override this method atomically.
    fn create_with_agent(
        &self,
        _owner: &Owner,
        _key: &RequestKey,
        _fingerprint: &Fingerprint,
        _session: &SessionId,
        _agent: &str,
    ) -> impl Future<Output = Stored<SessionId, Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Create a session with agent metadata bound to an explicit admission generation.
    ///
    /// # Errors
    /// Defaults to [`StoreError::Unsupported`].
    fn create_with_agent_in_generation(
        &self,
        _owner: &Owner,
        _key: &RequestKey,
        _fingerprint: &Fingerprint,
        _session: &SessionId,
        _agent: &str,
        _generation: AdmissionGeneration,
    ) -> impl Future<Output = Stored<SessionId, Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Foreign and closed sessions are indistinguishable from missing ones.
    ///
    /// # Errors
    /// Reports storage unavailability or corruption, not false absence.
    fn exists(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl Future<Output = Stored<bool, Self::Error>> + Send;

    /// Returns the recorded kind of an open owned session.
    ///
    /// # Errors
    /// Reports storage unavailability or corruption, not false absence.
    fn session_kind(
        &self,
        _owner: &Owner,
        _session: &SessionId,
    ) -> impl Future<Output = Stored<Option<SessionKind>, Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Returns the concrete agent id bound to an open owned agent session.
    ///
    /// # Errors
    /// Reports storage unavailability or corruption, not false absence.
    fn session_agent(
        &self,
        _owner: &Owner,
        _session: &SessionId,
    ) -> impl Future<Output = Stored<Option<String>, Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Records concrete agent metadata for an open owned agent session.
    ///
    /// # Errors
    /// Returns [`StoreError::Unsupported`] by default.
    fn record_session_agent(
        &self,
        _owner: &Owner,
        _session: &SessionId,
        _agent: &str,
    ) -> impl Future<Output = Stored<(), Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Close an owned session idempotently.
    ///
    /// # Errors
    /// Missing for a foreign session; conflict while work is pending.
    fn close(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl Future<Output = Stored<(), Self::Error>> + Send;

    /// Retire terminal records and tombstones below `new_floor` for one session.
    ///
    /// # Errors
    /// Defaults to [`StoreError::Unsupported`]. Fails with [`StoreError::Conflict`]
    /// on floor regression or while non-terminal/live retained work remains below `new_floor`.
    fn retire_session_generation(
        &self,
        _owner: &Owner,
        _session: &SessionId,
        _new_floor: AdmissionGeneration,
    ) -> impl Future<Output = Stored<usize, Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Retire sessionless terminal records and tombstones below `new_floor` for `owner`.
    ///
    /// # Errors
    /// Defaults to [`StoreError::Unsupported`].
    fn retire_sessionless_generation(
        &self,
        _owner: &Owner,
        _new_floor: AdmissionGeneration,
    ) -> impl Future<Output = Stored<usize, Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Retire closed sessions and their terminal evidence strictly below `new_floor`.
    ///
    /// # Errors
    /// Defaults to [`StoreError::Unsupported`].
    fn retire_closed_sessions(
        &self,
        _owner: &Owner,
        _new_floor: AdmissionGeneration,
    ) -> impl Future<Output = Stored<usize, Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Retire all sessions, terminal records, and tombstones of `owner` below `new_floor`.
    ///
    /// # Errors
    /// Defaults to [`StoreError::Unsupported`].
    fn retire_scope(
        &self,
        _owner: &Owner,
        _new_floor: AdmissionGeneration,
    ) -> impl Future<Output = Stored<usize, Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Verify the exact owner, open session and execution association.
    ///
    /// # Errors
    /// Reports any inability to verify the relationship.
    fn belongs_to_session(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
        session: &SessionId,
    ) -> impl Future<Output = Stored<bool, Self::Error>> + Send;

    /// Look up a prior admission without reserving an ID or consuming capacity.
    ///
    /// # Errors
    /// Missing for foreign or closed sessions, retired for retired generations,
    /// conflict if the scoped key already commits to another fingerprint.
    fn receipt(
        &self,
        owner: &Owner,
        submission: &Submission,
    ) -> impl Future<Output = Stored<Option<ExecutionId>, Self::Error>> + Send;

    /// Establish exactly one initial state and receipt for this request.
    ///
    /// # Errors
    /// Invisible or closed sessions yield missing. Retired generations yield retired.
    /// A changed fingerprint or reused candidate execution ID yields conflict.
    fn admit(
        &self,
        owner: &Owner,
        submission: &Submission,
    ) -> impl Future<Output = Stored<Admission, Self::Error>> + Send;

    /// Read a single coherent snapshot.
    ///
    /// # Errors
    /// Missing for unknown or foreign work; corruption for invalid states.
    fn snapshot(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
    ) -> impl Future<Output = Stored<Snapshot, Self::Error>> + Send;

    /// Check scope and expected revision, apply [`Snapshot::advance`], and
    /// commit state and observation atomically before returning success.
    ///
    /// # Errors
    /// Reject stale or illegal changes; never dispatch on backend error.
    fn change(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
        expected: Revision,
        change: Change<'_>,
    ) -> impl Future<Output = Stored<Snapshot, Self::Error>> + Send;

    /// Atomically request cancellation against the current scoped state.
    ///
    /// # Errors
    /// Missing for unknown or foreign work; propagate storage, ownership,
    /// counter exhaustion, and ambiguous commitment failures.
    fn request_cancel(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
    ) -> impl Future<Output = Stored<Snapshot, Self::Error>> + Send;

    /// Read one consecutive committed observation after a host cursor.
    ///
    /// # Errors
    /// Conflict for a cursor ahead of the snapshot; reject gaps as corruption.
    fn next(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
        after: Cursor,
    ) -> impl Future<Output = Stored<Option<(Cursor, Observation)>, Self::Error>> + Send;

    /// Obtain the bounded non-terminal set at exclusive startup.
    ///
    /// # Errors
    /// Fail with limit rather than returning a partial set; reject incoherent
    /// records without mutating them or records of other owners.
    fn pending(
        &self,
        owner: &Owner,
        bound: NonZeroUsize,
    ) -> impl Future<Output = Stored<Vec<(ExecutionId, Snapshot)>, Self::Error>> + Send;
}
