//! Owner-scoped atomic admission, observation and reconciliation.

use std::{error::Error, future::Future, num::NonZeroUsize};

use crate::{
    Change, Cursor, ExecutionId, Fingerprint, Observation, Owner, RequestKey, RetentionPolicy,
    Revision, SessionId, Snapshot,
};

/// Host request commitment. The prompt stays with the single dispatch owner;
/// a fingerprint must include the validated binding and exact input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Submission {
    session: Option<SessionId>,
    key: RequestKey,
    fingerprint: Fingerprint,
    execution: ExecutionId,
    retention: Option<RetentionPolicy>,
}

impl Submission {
    /// Associates an unused execution ID with the scoped request key.
    #[must_use]
    pub const fn new(
        session: Option<SessionId>,
        key: RequestKey,
        fingerprint: Fingerprint,
        execution: ExecutionId,
    ) -> Self {
        Self {
            session,
            key,
            fingerprint,
            execution,
            retention: None,
        }
    }

    /// Opt in before admission. Exact receipt equality includes this policy.
    #[must_use]
    pub fn with_retention(mut self, policy: RetentionPolicy) -> Self {
        self.retention = Some(policy);
        self
    }

    /// Immutable policy to reserve with a fresh receipt, if requested.
    #[must_use]
    pub const fn retention(&self) -> Option<&RetentionPolicy> {
        self.retention.as_ref()
    }

    /// Optional grouping. Embedded execution does not require a session.
    #[must_use]
    pub fn session(&self) -> Option<&SessionId> {
        self.session.as_ref()
    }

    /// Stable key scoped to the owner, operation and optional session.
    #[must_use]
    pub const fn key(&self) -> &RequestKey {
        &self.key
    }

    /// Commitment to the effective request, excluding the proposed execution ID.
    #[must_use]
    pub const fn fingerprint(&self) -> &Fingerprint {
        &self.fingerprint
    }

    /// Candidate ID, discarded when an identical request already exists.
    #[must_use]
    pub const fn execution(&self) -> &ExecutionId {
        &self.execution
    }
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
    /// Record does not exist or is outside the caller's active scope.
    #[error("record unavailable")]
    Missing,
    /// Stale revision, illegal change or incompatible reuse of an identity.
    #[error("conflicting mutation")]
    Conflict,
    /// The operation would exceed the work or storage envelope.
    #[error("capacity exceeded")]
    Limit,
    /// Fresh retained admission exceeded the available slots before any
    /// receipt or reservation committed; never report this after dispatch.
    #[error("retained result capacity exceeded")]
    ResultCapacity,
    /// Trusted wall clock is unavailable or cannot represent the expiry.
    #[error("retention clock unavailable")]
    ClockUnavailable,
    /// Trusted time precedes an already observed clock floor.
    #[error("retention clock rollback")]
    ClockRollback,
    /// Untrustworthy stored data. Do not replay or silently repair it.
    #[error("incoherent stored record")]
    Corrupt,
    /// Failure of a specific adapter. The outcome of a write can be ambiguous.
    #[error("storage failure")]
    Backend(#[source] E),
}

/// Result of a scoped store operation with adapter-specific error source.
pub type Stored<T, E> = Result<T, StoreError<E>>;

/// Authoritative execution store. Bind each call to the currently authorized
/// owner; a borrowed ID does not confer a grant. Adapters isolate blocking I/O
/// from the async caller. Dropping a polled mutation future does not prove
/// non-commit; retain resource ownership for work that can continue afterward.
/// Never run external effects in a transaction or expose this port to extensions.
///
/// Mutations check scope, preconditions and capacity atomically. Rejecting
/// an invalid request leaves all prior state intact. A backend failure is not
/// proof that the transaction did not commit; reconcile without resending.
pub trait Store {
    /// Typed operational cause, never a formatted substitute.
    type Error: Error + Send + Sync + 'static;

    /// Supports reserving and settling retained results in this store.
    const RETAINED_RESULTS: bool = false;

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

    /// Foreign and closed sessions are indistinguishable from missing ones.
    ///
    /// # Errors
    /// Reports storage unavailability or corruption, not false absence.
    fn exists(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl Future<Output = Stored<bool, Self::Error>> + Send;

    /// Close an owned session idempotently.
    ///
    /// # Errors
    /// Missing for a foreign session; conflict while work is pending.
    fn close(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl Future<Output = Stored<(), Self::Error>> + Send;

    /// Verify the exact owner, open session and execution association.
    /// This relationship alone does not grant authorization.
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
    /// Check the current owner and optional open session, then return the original
    /// execution for an identical scoped request. Ignore the proposed execution ID.
    /// A miss is not a reservation: [`Self::admit`] must repeat the check atomically.
    ///
    /// # Errors
    /// Missing for foreign or closed sessions, conflict if the scoped key already
    /// commits to another fingerprint or retention policy. Storage failures must not become misses.
    fn receipt(
        &self,
        owner: &Owner,
        submission: &Submission,
    ) -> impl Future<Output = Stored<Option<ExecutionId>, Self::Error>> + Send;

    /// Commit initial state, receipt and any result reservation atomically.
    /// Exact replay precedes capacity checks. Before fresh effects, reject
    /// unsupported retention, duration or encoded size, and verify expiry
    /// arithmetic using trusted admission time.
    ///
    /// # Errors
    /// Invisible or closed sessions yield missing. A changed fingerprint or
    /// retention policy for a prior receipt or a reused candidate execution ID
    /// on a fresh request yields conflict. An unsupported fresh policy or
    /// exhaustion never commits a receipt or a reservation.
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
    /// Accept retained completion only from Active and only for bytes that
    /// match the reserved encoding and maximum. Derive expiry from the trusted
    /// settlement sample with checked arithmetic. Commit the payload with the
    /// ordinary Completed transition, or reject the entire change.
    ///
    /// # Errors
    /// Reject stale or illegal changes; never dispatch on backend error.
    fn change(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
        expected: Revision,
        change: Change,
    ) -> impl Future<Output = Stored<Snapshot, Self::Error>> + Send;

    /// Atomically request cancellation against the current scoped state.
    ///
    /// Admitted work settles as cancelled, publishing a terminal observation
    /// and freeing any reservation. Active work enters Cancelling with its
    /// cursor and reservation unchanged.
    /// Cancelling and terminal work return the current snapshot unchanged.
    /// Return success only after the decision and its observation are committed.
    ///
    /// # Errors
    /// Missing for unknown or foreign work; propagate storage, ownership,
    /// counter exhaustion, and ambiguous commitment failures. Do not implement
    /// this as a read followed by a bounded retry of a caller-side CAS.
    fn request_cancel(
        &self,
        owner: &Owner,
        execution: &ExecutionId,
    ) -> impl Future<Output = Stored<Snapshot, Self::Error>> + Send;

    /// Read one consecutive committed observation after a host cursor. This
    /// never consumes the observation or causes a transition.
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

/// Close abandoned reservations without interpreting pending intent as a
/// decision to re-send. Only call under exclusive ownership before admission.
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
