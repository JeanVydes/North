//! Owner-scoped atomic admission, observation and reconciliation.

mod types;

pub use types::{Admission, GenerationWatermarks, SessionWatermark, StoreError, Stored, recover};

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

    /// Returns whether this store enforces monotonic admission generations.
    fn supports_generations(&self) -> bool {
        false
    }

    /// Marks observations for `execution` as durably acknowledged by the consumer
    /// (for example RAEP's journal), lifting the reclamation barrier on it.
    fn acknowledge_observations(
        &self,
        _owner: &Owner,
        _execution: &ExecutionId,
    ) -> impl Future<Output = Stored<(), Self::Error>> + Send {
        std::future::ready(Ok(()))
    }

    /// Reads persisted generation watermarks for `owner` during coordinator startup.
    ///
    /// # Errors
    /// Defaults to `Ok(None)` for stores without generation support.
    fn generation_watermarks(
        &self,
        _owner: &Owner,
    ) -> impl Future<Output = Stored<Option<GenerationWatermarks>, Self::Error>> + Send {
        std::future::ready(Ok(None))
    }

    /// Check support for replay, reservation before Fresh and atomic settlement.
    ///
    /// # Errors
    /// Defaults to [`StoreError::Unsupported`].
    fn check_result_support(&self) -> Stored<(), Self::Error> {
        Err(StoreError::Unsupported)
    }

    /// Read under a live grant for the exact scope, checking expiry at disclosure.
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

    /// Create a session bound to an explicit admission generation or replay its receipt.
    ///
    /// # Errors
    /// Defaults to [`StoreError::Unsupported`].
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
    /// Defaults to [`StoreError::Unsupported`].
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

    /// Create a session with agent metadata bound to an explicit generation.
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
    fn session_kind(
        &self,
        _owner: &Owner,
        _session: &SessionId,
    ) -> impl Future<Output = Stored<Option<SessionKind>, Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Returns the concrete agent id bound to an open owned agent session.
    fn session_agent(
        &self,
        _owner: &Owner,
        _session: &SessionId,
    ) -> impl Future<Output = Stored<Option<String>, Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Records concrete agent metadata for an open owned agent session.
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
    fn retire_session_generation(
        &self,
        _owner: &Owner,
        _session: &SessionId,
        _new_floor: AdmissionGeneration,
    ) -> impl Future<Output = Stored<usize, Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Retire sessionless terminal records and tombstones below `new_floor`.
    fn retire_sessionless_generation(
        &self,
        _owner: &Owner,
        _new_floor: AdmissionGeneration,
    ) -> impl Future<Output = Stored<usize, Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Retire closed sessions and their terminal evidence strictly below `new_floor`.
    fn retire_closed_sessions(
        &self,
        _owner: &Owner,
        _new_floor: AdmissionGeneration,
    ) -> impl Future<Output = Stored<usize, Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Retire all sessions, terminal records, and tombstones of `owner` below `new_floor`.
    fn retire_scope(
        &self,
        _owner: &Owner,
        _new_floor: AdmissionGeneration,
    ) -> impl Future<Output = Stored<usize, Self::Error>> + Send {
        std::future::ready(Err(StoreError::Unsupported))
    }

    /// Verify the exact owner, open session and execution association.
    fn belongs_to_session(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
        session: &SessionId,
    ) -> impl Future<Output = Stored<bool, Self::Error>> + Send;

    /// Look up a prior admission without reserving an ID or consuming capacity.
    fn receipt(
        &self,
        owner: &Owner,
        submission: &Submission,
    ) -> impl Future<Output = Stored<Option<ExecutionId>, Self::Error>> + Send;

    /// Establish exactly one initial state and receipt for this request.
    fn admit(
        &self,
        owner: &Owner,
        submission: &Submission,
    ) -> impl Future<Output = Stored<Admission, Self::Error>> + Send;

    /// Read a single coherent snapshot.
    fn snapshot(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
    ) -> impl Future<Output = Stored<Snapshot, Self::Error>> + Send;

    /// Check scope and expected revision, apply [`Snapshot::advance`], and commit atomically.
    fn change(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
        expected: Revision,
        change: Change<'_>,
    ) -> impl Future<Output = Stored<Snapshot, Self::Error>> + Send;

    /// Atomically request cancellation against the current scoped state.
    fn request_cancel(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
    ) -> impl Future<Output = Stored<Snapshot, Self::Error>> + Send;

    /// Read one consecutive committed observation after a host cursor.
    fn next(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
        after: Cursor,
    ) -> impl Future<Output = Stored<Option<(Cursor, Observation)>, Self::Error>> + Send;

    /// Obtain the bounded non-terminal set at exclusive startup.
    fn pending(
        &self,
        owner: &Owner,
        bound: NonZeroUsize,
    ) -> impl Future<Output = Stored<Vec<(ExecutionId, Snapshot)>, Self::Error>> + Send;
}
