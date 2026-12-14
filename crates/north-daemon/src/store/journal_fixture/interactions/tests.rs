//! Test transaction-local projection independently of admission and replay.

use super::super::Journal;
use super::*;
use north_runtime::{Owner, PrincipalId, ScopeId};
use raep_core::Fingerprint;
use raep_types::{
    ApprovalDecision, ErrorCode, ExecutionId, InteractionAnswer, InteractionEvent,
    InteractionOpened, InteractionRequest, InvocationId, Observed, Principal, ProtocolError,
    SessionId, StandardErrorCode, SubjectId,
};
use std::path::Path;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn open(path: &Path) -> Check<Journal> {
    Ok(Journal::open(
        path,
        Owner::new(PrincipalId::new("owner")?, ScopeId::new("scope")?),
    )?)
}

fn reply(session: &SessionId, id: &InteractionId) -> Check<OperationReservation> {
    Ok(OperationReservation {
        allow_effect: true,
        session: session.clone(),
        key: OperationKey::new(
            Principal {
                subject: SubjectId::new("owner")?,
                tenant: None,
            },
            ResourceRef::Session(session.clone()),
            InvocationId::generate(),
        ),
        fingerprint: Fingerprint::new([1; 32]),
        now_millis: 19,
        retention_millis: 100,
        intent: OperationIntent::RespondInteraction {
            interaction: id.clone(),
            answer: Box::new(InteractionAnswer::Approval(ApprovalDecision::Deny)),
        },
        retry_with_stable_key: false,
    })
}

fn opened(execution: &ExecutionId, id: &InteractionId) -> Event {
    Event::Interaction(Observed {
        execution: execution.clone(),
        value: InteractionEvent::Opened(InteractionOpened {
            id: id.clone(),
            expires_at_ms: 20,
            request: InteractionRequest::Approval("fixture".into()),
        }),
    })
}

#[test]
fn claim_survives_reopen_and_wrong_settlement_never_releases_it() -> Check {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("db");
    let db = open(&path)?;
    let session = SessionId::generate();
    let id = InteractionId::generate();
    let first = reply(&session, &id)?;
    let second = reply(&session, &id)?;
    let token = db.acquire(session.as_str(), "holder", 50)?.fencing_token;
    db.fenced(&session, token, |tx| {
        let key = db.key(&session);
        observe(tx, key, &opened(&ExecutionId::generate(), &id), 1)?;
        assert_eq!(claim(tx, key, &first)?, Ok(()));
        Ok(())
    })?;
    drop(db);
    let db = open(&path)?;
    let key = db.key(&session);
    let rejected = Response::Rejected(ProtocolError::new(
        ErrorCode::Standard(StandardErrorCode::Forbidden),
        "denied",
    ));
    assert!(
        db.fenced(&session, token, |tx| settle(
            tx,
            key,
            &second.key,
            &id,
            &rejected
        ))
        .is_err()
    );
    db.fenced(&session, token, |tx| {
        assert_eq!(claim(tx, key, &second)?, Err(InteractionDenial::Conflict));
        settle(tx, key, &first.key, &id, &rejected)?;
        assert_eq!(claim(tx, key, &second)?, Ok(()));
        settle(
            tx,
            key,
            &second.key,
            &id,
            &Response::InteractionReceived(id.clone()),
        )?;
        assert_eq!(claim(tx, key, &first)?, Err(InteractionDenial::Conflict));
        Ok(())
    })?;
    Ok(())
}

#[test]
fn rollback_expiry_and_close_before_settlement() -> Check {
    let dir = tempfile::tempdir()?;
    let db = open(&dir.path().join("db"))?;
    let session = SessionId::generate();
    let key = db.key(&session);
    let token = db.acquire(session.as_str(), "holder", 50)?.fencing_token;
    let execution = ExecutionId::generate();
    let id = InteractionId::generate();
    let request = reply(&session, &id)?;
    db.fenced(&session, token, |tx| {
        observe(tx, key, &opened(&execution, &id), 1)
    })?;
    assert_eq!(
        db.fenced(&session, token, |tx| {
            assert_eq!(claim(tx, key, &request)?, Ok(()));
            check_bound(tx, key, 0)
        }),
        Err(DurableStorageError::RecoveryLimit { max: 0 })
    );
    db.fenced(&session, token, |tx| {
        let expired = OperationReservation {
            now_millis: 20,
            ..request.clone()
        };
        assert_eq!(
            claim(tx, key, &expired)?,
            Err(InteractionDenial::InvalidPrecondition)
        );
        assert_eq!(claim(tx, key, &request)?, Ok(()));
        let event = Event::Interaction(Observed {
            execution,
            value: InteractionEvent::Resolved(id.clone()),
        });
        observe(tx, key, &event, 1)?;
        settle(
            tx,
            key,
            &request.key,
            &id,
            &Response::InteractionReceived(id.clone()),
        )?;
        check_bound(tx, key, 0)?;
        assert_eq!(claim(tx, key, &request)?, Err(InteractionDenial::NotFound));
        Ok(())
    })?;
    Ok(())
}

#[test]
fn duplicate_stored_keys_cannot_silently_replace_a_challenge() -> Check {
    let dir = tempfile::tempdir()?;
    let db = open(&dir.path().join("db"))?;
    let session = SessionId::generate();
    let key = db.key(&session);
    let token = db.acquire(session.as_str(), "holder", 50)?.fencing_token;
    db.fenced(&session, token, |tx| {
        observe(
            tx,
            key,
            &opened(&ExecutionId::generate(), &InteractionId::generate()),
            1,
        )?;
        let encoded = codec::encode_record(&load(tx, key)?)?;
        let contents = encoded
            .strip_prefix(b"{")
            .and_then(|v| v.strip_suffix(b"}"))
            .ok_or_else(|| invalid("unexpected ledger encoding"))?;
        let duplicate = [b"{".as_slice(), contents, b",", contents, b"}"].concat();
        let [p, s, id] = key;
        tx.execute(
            "UPDATE interaction_ledgers SET body=? WHERE principal=? AND scope=? AND session=?",
            params![duplicate, p, s, id],
        )
        .map_err(|e| sql(&e))?;
        Ok(())
    })?;
    assert!(matches!(
        db.fenced(&session, token, |tx| check_bound(tx, key, 1)),
        Err(DurableStorageError::Integrity(_))
    ));
    Ok(())
}

#[test]
fn uncertain_receipt_never_reopens_a_claim_on_stable_retry() -> Check {
    use raep_ports::DurableAdmission;

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("db");
    let db = open(&path)?;
    let session = SessionId::generate();
    let id = InteractionId::generate();
    let token = db.acquire(session.as_str(), "holder", 50)?.fencing_token;
    db.stream(session.as_str(), token)?;
    db.fenced(&session, token, |tx| {
        observe(
            tx,
            db.key(&session),
            &opened(&ExecutionId::generate(), &id),
            1,
        )
    })?;
    let mut request = reply(&session, &id)?;
    assert_eq!(
        db.reserve_operation(&request, token)?,
        DurableAdmission::Reserved
    );
    drop(db);
    let db = open(&path)?;
    db.recover_fixture(session.as_str(), 1, 4096, 1, token)?;
    request.retry_with_stable_key = true;
    assert_eq!(
        db.reserve_operation(&request, token)?,
        DurableAdmission::Indeterminate
    );
    assert_eq!(
        db.reserve_operation(&reply(&session, &id)?, token)?,
        DurableAdmission::InteractionDenied(InteractionDenial::Conflict)
    );
    db.remove(session.as_str(), token)?;
    assert_eq!(
        db.reserve_operation(&reply(&session, &id)?, token)?,
        DurableAdmission::InteractionDenied(InteractionDenial::NotFound)
    );
    Ok(())
}
