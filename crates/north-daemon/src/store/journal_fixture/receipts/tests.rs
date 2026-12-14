//! Synthetic public-port values, not grants or host evidence.
mod boundaries;
use super::super::WallMillis;
use super::*;
use north_runtime::{Owner, PrincipalId, ScopeId};
use raep_core::{Fingerprint, OperationKey};
use raep_ports::{DurableAdmission::*, PendingSubmission};
use raep_types::{
    CapabilitySet, Content, ContentPart, ExecutionId, InvocationId, Message, MessageId, Principal,
    ResourceRef, SessionId, StandardCapability, SubjectId, TenantId,
};
use std::path::Path;

pub(super) type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

pub(super) fn database(path: &Path) -> Check<Journal> {
    Ok(Journal::open(
        path,
        Owner::new(PrincipalId::new("owner")?, ScopeId::new("work")?),
    )?)
}

pub(super) fn command() -> Check<OperationReservation> {
    let session = SessionId::generate();
    let key = OperationKey::new(
        Principal {
            subject: SubjectId::new("a:b")?,
            tenant: Some(TenantId::new("c")?),
        },
        ResourceRef::Session(session.clone()),
        InvocationId::generate(),
    );
    Ok(OperationReservation {
        session,
        key,
        fingerprint: Fingerprint::new([42; 32]),
        intent: OperationIntent::Command,
        now_millis: 1000,
        retention_millis: 100,
        allow_effect: true,
        retry_with_stable_key: false,
    })
}

pub(super) fn submission(text: String) -> Check<OperationReservation> {
    Ok(OperationReservation {
        intent: OperationIntent::Submission {
            input: Box::new(Message {
                id: MessageId::generate(),
                content: Content::new(vec![ContentPart::Text(text)])?,
            }),
            negotiated: [StandardCapability::ClientTools].into_iter().collect(),
        },
        ..command()?
    })
}

pub(super) fn reserve(
    db: &Journal,
    request: &OperationReservation,
    token: u64,
    expected: &DurableAdmission,
) -> Check {
    assert_eq!(&db.reserve_operation(request, token)?, expected);
    Ok(())
}

pub(super) fn prepared_input(
    db: &Journal,
    request: &OperationReservation,
    token: u64,
) -> Check<PendingSubmission> {
    let mut rows = db.fenced(&request.session, token, |tx| {
        prepared(tx, db.key(&request.session), 1)
    })?;
    assert_eq!(rows.len(), 1);
    Ok(rows.pop().ok_or("missing input")?)
}

#[test]
fn prepared_survives_reopen_reclaim_and_changed_peer_offer() -> Check {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("db");
    let db = database(&path)?;
    let mut request = submission("café 🧭".into())?;
    let token = db
        .acquire(request.session.as_str(), "holder", 10)?
        .fencing_token;
    reserve(&db, &request, token, &Reserved)?;
    reserve(&db, &request, token, &InFlight)?;
    let original = prepared_input(&db, &request, token)?;
    let OperationIntent::Submission { input, negotiated } = &mut request.intent else {
        return Err("expected submission".into());
    };
    assert_eq!(original.input, **input);
    assert_eq!(&original.negotiated, negotiated);
    *negotiated = CapabilitySet::new();
    drop(db);
    let db = database(&path)?;
    let snap = db.recover_fixture(request.session.as_str(), 4, 65536, 1, token)?;
    assert_eq!(
        snap.pending_submissions.as_slice(),
        std::slice::from_ref(&original)
    );
    assert_eq!(snap.high_water, 0);
    assert!(snap.entries.is_empty() && snap.pending_executions.is_empty());
    request.now_millis = i64::MAX;
    reserve(&db, &request, token, &Indeterminate)?;
    request.retry_with_stable_key = true;
    request.allow_effect = false;
    reserve(&db, &request, token, &EffectLimit)?;
    request.allow_effect = true;
    reserve(&db, &request, token, &Reserved)?;
    reserve(&db, &request, token, &InFlight)?;
    assert_eq!(prepared_input(&db, &request, token)?, original);
    Ok(())
}

#[test]
fn scoped_key_is_structural_and_cannot_move_sessions() -> Check {
    let dir = tempfile::tempdir()?;
    let db = database(&dir.path().join("db"))?;
    let request = command()?;
    let token = db
        .acquire(request.session.as_str(), "holder", 10)?
        .fencing_token;
    reserve(&db, &request, token, &Reserved)?;
    let mut different = request.clone();
    different.session = SessionId::generate();
    let other = db
        .acquire(different.session.as_str(), "other", 10)?
        .fencing_token;
    reserve(&db, &different, other, &Conflict)?;
    different = request.clone();
    different.fingerprint = Fingerprint::new([0; 32]);
    different.allow_effect = false;
    reserve(&db, &different, token, &Conflict)?;
    different = request.clone();
    different.key = OperationKey::new(
        Principal {
            subject: SubjectId::new("a")?,
            tenant: Some(TenantId::new("b:c")?),
        },
        request.key.resource().clone(),
        request.key.invocation().clone(),
    );
    reserve(&db, &different, token, &Reserved)?;
    let snap = db.recover_fixture(request.session.as_str(), 4, 65536, 2, token)?;
    assert_eq!(snap.pending_submissions.as_slice(), []);
    reserve(&db, &request, token, &Indeterminate)?;
    Ok(())
}

#[test]
fn failed_snapshot_and_oversized_input_leave_no_partial_transition() -> Check {
    let dir = tempfile::tempdir()?;
    let db = database(&dir.path().join("db"))?;
    let mut request = submission("\0".repeat(17_000))?;
    let token = db
        .acquire(request.session.as_str(), "holder", 10)?
        .fencing_token;
    assert!(matches!(
        db.reserve_operation(&request, token),
        Err(DurableStorageError::Capacity { .. })
    ));
    request.intent = submission("first".into())?.intent;
    reserve(&db, &request, token, &Reserved)?;
    let mut other = request.clone();
    other.key = OperationKey::new(
        request.key.principal().clone(),
        request.key.resource().clone(),
        InvocationId::generate(),
    );
    reserve(&db, &other, token, &Reserved)?;
    let limit = DurableStorageError::RecoveryLimit { max: 1 };
    assert_eq!(
        db.recover_fixture(request.session.as_str(), 1, 4096, 1, token),
        Err(limit.clone())
    );
    assert_eq!(
        db.fenced(&request.session, token, |tx| prepared(
            tx,
            db.key(&request.session),
            1
        )),
        Err(limit)
    );
    reserve(&db, &request, token, &InFlight)?;
    reserve(&db, &other, token, &InFlight)?;
    Ok(())
}

#[test]
fn expiration_does_not_reclaim_a_streamless_reservation() -> Check {
    let dir = tempfile::tempdir()?;
    let db = database(&dir.path().join("db"))?;
    let request = submission("pending".into())?;
    let first = db
        .acquire(request.session.as_str(), "first", 10)?
        .fencing_token;
    reserve(&db, &request, first, &Reserved)?;
    db.advance_to(WallMillis(10))?;
    db.acquire("unrelated", "other", 10)?;
    let next = db
        .acquire(request.session.as_str(), "next", 10)?
        .fencing_token;
    assert!(next > first);
    assert_eq!(
        db.reserve_operation(&request, first),
        Err(DurableStorageError::StaleOwner {
            fencing_token: first
        })
    );
    reserve(&db, &request, next, &InFlight)?;
    assert_eq!(prepared_input(&db, &request, next)?.key, request.key);
    Ok(())
}

#[test]
fn capacity_never_displaces_an_unresolved_identity() -> Check {
    let dir = tempfile::tempdir()?;
    let db = database(&dir.path().join("db"))?;
    let request = command()?;
    let token = db
        .acquire(request.session.as_str(), "holder", 10)?
        .fencing_token;
    reserve(&db, &request, token, &Reserved)?;
    let mut extra = request.clone();
    for _ in 1..MAX_OPERATIONS {
        extra.key = OperationKey::new(
            request.key.principal().clone(),
            ResourceRef::Execution(ExecutionId::generate()),
            InvocationId::generate(),
        );
        reserve(&db, &extra, token, &Reserved)?;
    }
    extra.key = OperationKey::new(
        request.key.principal().clone(),
        request.key.resource().clone(),
        InvocationId::generate(),
    );
    extra.allow_effect = false;
    reserve(&db, &extra, token, &EffectLimit)?;
    extra.allow_effect = true;
    assert_eq!(
        db.reserve_operation(&extra, token),
        Err(DurableStorageError::Capacity {
            max: MAX_OPERATIONS
        })
    );
    reserve(&db, &request, token, &InFlight)?;
    Ok(())
}

#[test]
fn inconsistent_prepared_index_fails_closed() -> Check {
    let dir = tempfile::tempdir()?;
    let db = database(&dir.path().join("db"))?;
    let request = submission("original".into())?;
    let token = db
        .acquire(request.session.as_str(), "holder", 10)?
        .fencing_token;
    reserve(&db, &request, token, &Reserved)?;
    db.fenced(&request.session, token, |tx| {
        tx.execute("UPDATE operations SET fingerprint=zeroblob(32)", [])
            .map_err(|e| sql(&e))?;
        Ok(())
    })?;
    assert!(matches!(
        db.recover_fixture(request.session.as_str(), 1, 4096, 1, token),
        Err(DurableStorageError::Integrity(_))
    ));
    Ok(())
}
