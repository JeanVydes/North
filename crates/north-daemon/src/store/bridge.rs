//! Disposable cross-ledger transaction fixture. A protocol reservation is not dispatch authority.
use north_runtime::{Admission, Owner, SessionId, StoreError, Submission};
use raep_core::OperationKey;
use raep_ports::{DurableStorageError, InvocationContext, OperationIntent, OperationReservation};
use raep_types::ResourceRef;
use rusqlite::{Connection, TransactionBehavior};

use super::{ResultOf, SqliteStore, exists, insert_admitted, lookup, sql};

mod marker;
mod registration;
use registration::registered;
pub(super) use registration::{check_created, claim, register, stream};
#[cfg(test)]
mod tests;

pub(super) const DDL: &str = include_str!("bridge.sql");

pub(crate) enum GuardedAdmission {
    Continue(Admission),
    /// Exact excluded absence after irreversible sealing, not a retry grant.
    SealedNoStart,
}

fn integrity() -> DurableStorageError {
    DurableStorageError::Integrity("invalid guarded journal state".into())
}

fn storage() -> DurableStorageError {
    DurableStorageError::Backend("guarded journal database failure".into())
}

fn coordinates<'a>(owner: &'a Owner, session: &'a SessionId) -> [&'a str; 3] {
    [
        owner.principal().as_str(),
        owner.scope().as_str(),
        session.as_str(),
    ]
}

fn matches_key(owner: &Owner, id: &raep_types::SessionId, key: &OperationKey) -> bool {
    key.principal().tenant.is_none()
        && key.principal().subject.as_str() == owner.principal().as_str()
        && matches!(key.resource(), ResourceRef::Session(session) if session == id)
}

pub(super) fn reserve(
    db: &Connection,
    owner: &Owner,
    request: &OperationReservation,
    binding: &[u8; 32],
    token: u64,
) -> Result<(), DurableStorageError> {
    let OperationIntent::Submission { negotiated, .. } = &request.intent else {
        return Err(integrity());
    };
    if !matches_key(owner, &request.session, &request.key) {
        return Err(integrity());
    }
    let session = SessionId::new(request.session.as_str()).map_err(|_| integrity())?;
    let stream = stream(db, owner, &request.session)?;
    let (_, generation) = registered(db, owner, &session)?;
    let ctx = InvocationContext::new(
        request.key.clone(),
        request.fingerprint.clone(),
        negotiated.clone(),
    );
    let commitment = marker::Commitment::new(&ctx, binding)?;
    let coords = coordinates(owner, &session);
    let lease = marker::live_lease(db, coords, &stream)?;
    if u64::try_from(lease.token).ok() != Some(token) {
        return Err(DurableStorageError::StaleOwner {
            fencing_token: token,
        });
    }
    marker::reserve(db, coords, &commitment, &lease, generation)
}

pub(super) fn seal(
    db: &Connection,
    owner: &Owner,
    id: &raep_types::SessionId,
) -> Result<(), DurableStorageError> {
    let session = SessionId::new(id.as_str()).map_err(|_| integrity())?;
    let (_, generation) = registered(db, owner, &session)?;
    marker::seal_all(db, coordinates(owner, &session), generation)
}

pub(super) fn seal_one(
    db: &Connection,
    owner: &Owner,
    id: &raep_types::SessionId,
    key: &OperationKey,
) -> Result<(), DurableStorageError> {
    if !matches_key(owner, id, key) {
        return Err(integrity());
    }
    let session = SessionId::new(id.as_str()).map_err(|_| integrity())?;
    marker::seal_one(db, coordinates(owner, &session), key.invocation())
}

pub(super) fn check_settlement(
    db: &Connection,
    owner: &Owner,
    id: &raep_types::SessionId,
    key: &OperationKey,
    fingerprint: &raep_core::Fingerprint,
    response: &raep_types::Response,
) -> Result<(), DurableStorageError> {
    if !matches_key(owner, id, key) {
        return Err(integrity());
    }
    let session = SessionId::new(id.as_str()).map_err(|_| integrity())?;
    marker::settlement(
        db,
        coordinates(owner, &session),
        key.invocation(),
        fingerprint,
        response,
    )
}

#[derive(Clone, Copy)]
enum Purpose {
    Consume,
    ReadExisting,
}

fn guarded(
    store: &SqliteStore,
    owner: &Owner,
    submission: &Submission,
    ctx: &InvocationContext,
    binding: &[u8; 32],
    purpose: Purpose,
) -> ResultOf<GuardedAdmission> {
    if store.fixture_mode != super::bridge_schema::Mode::Guarded {
        return Err(StoreError::Corrupt);
    }
    let session = submission.session().ok_or(StoreError::Corrupt)?;
    let protocol_session =
        raep_types::SessionId::new(session.as_str()).map_err(|_| StoreError::Corrupt)?;
    if !matches_key(owner, &protocol_session, ctx.key()) {
        return Err(StoreError::Corrupt);
    }
    let commitment = marker::Commitment::new(ctx, binding).map_err(|_| StoreError::Corrupt)?;
    if submission.key() != &commitment.request
        || submission.fingerprint() != &commitment.fingerprint
    {
        return Err(StoreError::Conflict);
    }
    store.transaction(TransactionBehavior::Immediate, |db| {
        if !exists(db, owner, session)? {
            return Err(StoreError::Corrupt);
        }
        let stream = stream(db, owner, &protocol_session).map_err(|_| StoreError::Corrupt)?;
        let (_, generation) = registered(db, owner, session).map_err(|_| StoreError::Corrupt)?;
        let coords = coordinates(owner, session);
        let lease = marker::live_lease(db, coords, &stream).map_err(|_| StoreError::Corrupt)?;
        super::journal_fixture::check_active_submission(db, owner, &protocol_session, ctx)
            .map_err(|_| StoreError::Corrupt)?;
        let record = marker::read(db, coords, &commitment).map_err(|_| StoreError::Corrupt)?;
        match (record.phase, lookup(db, owner, submission)?) {
            (marker::Phase::Consumed(known), Some(execution)) if known == execution => {
                Ok(GuardedAdmission::Continue(Admission::Replay(execution)))
            }
            (marker::Phase::Sealed, None) => Ok(GuardedAdmission::SealedNoStart),
            (marker::Phase::Fresh, None)
                if matches!(purpose, Purpose::Consume)
                    && record.lease == lease
                    && record.generation == generation =>
            {
                let admission = insert_admitted(db, owner, submission)?;
                marker::consume(db, coords, &commitment, submission.execution())?;
                Ok(GuardedAdmission::Continue(admission))
            }
            _ => Err(StoreError::Corrupt),
        }
    })
}

pub(crate) fn admit(
    store: &SqliteStore,
    owner: &Owner,
    submission: &Submission,
    ctx: &InvocationContext,
    binding: &[u8; 32],
) -> ResultOf<GuardedAdmission> {
    guarded(store, owner, submission, ctx, binding, Purpose::Consume)
}

pub(crate) fn reconcile(
    store: &SqliteStore,
    owner: &Owner,
    submission: &Submission,
    ctx: &InvocationContext,
    binding: &[u8; 32],
) -> ResultOf<GuardedAdmission> {
    guarded(
        store,
        owner,
        submission,
        ctx,
        binding,
        Purpose::ReadExisting,
    )
}
