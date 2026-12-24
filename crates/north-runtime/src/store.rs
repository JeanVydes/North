//! Owner-scoped atomic admission, observation and reconciliation.

use std::{error::Error, future::Future, num::NonZeroUsize};

use crate::{
    Change, Cursor, ExecutionId, Fingerprint, InvalidInput, Observation, Owner, RequestKey,
    RetentionPolicy, Revision, SessionId, SessionKind, Snapshot,
};

/// Commits to the exact input and validated binding; its prompt stays with the sole dispatcher.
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

    /// Result policy included in authoritative receipt equality, when present.
    #[must_use]
    pub const fn retention(&self) -> Option<&RetentionPolicy> {
        self.retention.as_ref()
    }

    /// Request pre-effect reservation for a behavior’s exact retained result.
    /// A session must opt into release of its body on Close.
    ///
    /// # Errors
    /// Rejects a lifetime that does not match this submission's session scope.
    pub fn with_retention(mut self, policy: RetentionPolicy) -> Result<Self, InvalidInput> {
        if policy.lifetime().is_sessioned() != self.session.is_some() {
            return Err(InvalidInput::ResultScope);
        }
        self.retention = Some(policy);
        Ok(self)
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
    /// This store or profile does not implement the requested result guarantee.
    #[error("unsupported retention")]
    Unsupported,
    /// Record does not exist or is outside the caller's active scope.
    #[error("record unavailable")]
    Missing,
    /// Stale revision, illegal change or incompatible reuse of an identity.
    #[error("conflicting mutation")]
    Conflict,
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
    /// Foreign, missing and closed sessions return `None`. A backend that
    /// does not persist session kinds returns [`StoreError::Unsupported`].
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
    /// commits to another fingerprint. Storage failures must not become misses.
    fn receipt(
        &self,
        owner: &Owner,
        submission: &Submission,
    ) -> impl Future<Output = Stored<Option<ExecutionId>, Self::Error>> + Send;

    /// Establish exactly one initial state and receipt for this request.
    ///
    /// # Errors
    /// Invisible or closed sessions yield missing. A changed fingerprint or
    /// a reused candidate execution ID on a fresh request yields conflict.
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
    /// Admitted work settles as cancelled with a terminal observation. Active
    /// work becomes cancelling without advancing the observation cursor.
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
