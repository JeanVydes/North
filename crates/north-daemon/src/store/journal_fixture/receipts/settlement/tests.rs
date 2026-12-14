//! Transaction witnesses against the public RAEP receipt and checkpoint types.
use super::super::{OperationReservation, tests::*};
use super::*;
use raep_ports::{DurableAdmission::*, ObservationCursor};
use raep_types::{
    ContractVersion, Envelope, Event, EventPosition, ExecutionAccepted, ExecutionId,
    ExecutionLifecycle, ExecutionObservation, ExecutionObservationPayload, ExtensionName, FrameId,
    OperationContractId, Sequence, StreamPosition,
};

fn admit(db: &Journal, r: &OperationReservation) -> Check<u64> {
    let token = db.acquire(r.session.as_str(), "owner", 10)?.fencing_token;
    reserve(db, r, token, &Reserved)?;
    Ok(token)
}

fn first(
    db: &Journal,
    r: &OperationReservation,
    token: u64,
    id: ExecutionId,
    n: u64,
) -> Check<JournalEntry> {
    let position = StreamPosition {
        stream: db.stream(r.session.as_str(), token)?,
        sequence: Sequence::new(n).ok_or("sequence")?,
    };
    let event = Event::Execution(ExecutionObservationPayload {
        execution_id: id,
        observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Admitted),
    });
    Ok(JournalEntry {
        envelope: Envelope::new(
            FrameId::generate(),
            1000,
            EventPosition {
                session: r.session.clone(),
                position,
                request: None,
            },
            event,
        ),
        operation: Some(r.key.clone()),
        cursor: Some(ObservationCursor::new("first".to_owned())?),
    })
}

#[test]
fn uncertain_command_is_fenced_and_terminal_is_immutable() -> Check {
    let dir = tempfile::tempdir()?;
    let db = database(&dir.path().join("db"))?;
    let r = command()?;
    let token = admit(&db, &r)?;
    let mark = |fp| db.mark_operation_indeterminate(&r.session, &r.key, fp, token);
    let settle = |fp, out: &Response, t| db.settle_operation(&r.session, &r.key, fp, out, 1000, t);
    let wrong = Fingerprint::new([99; 32]);
    let closed = Response::Closed(r.session.clone());
    assert!(mark(&wrong).is_err());
    assert!(settle(&wrong, &closed, token).is_err());
    assert!(settle(&r.fingerprint, &closed, 0).is_err());
    reserve(&db, &r, token, &InFlight)?;
    mark(&r.fingerprint)?;
    reserve(&db, &r, token, &Indeterminate)?;
    assert!(
        settle(
            &r.fingerprint,
            &Response::Closed(SessionId::generate()),
            token
        )
        .is_err()
    );
    settle(&r.fingerprint, &closed, token)?;
    assert!(mark(&r.fingerprint).is_err());
    assert!(settle(&r.fingerprint, &closed, token).is_err());
    reserve(
        &db,
        &r,
        token,
        &Replayed {
            outcome: Box::new(closed),
        },
    )?;
    Ok(())
}

#[test]
fn append_failure_after_pending_insert_leaves_only_original_input() -> Check {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("db");
    let db = database(&path)?;
    let r = submission("input".into())?;
    let token = admit(&db, &r)?;
    let original = prepared_input(&db, &r, token)?;
    let execution = ExecutionId::generate();
    let out = Response::Accepted(ExecutionAccepted {
        execution: execution.clone(),
    });
    let event = first(&db, &r, token, execution.clone(), 1)?;
    let apply = |e: &JournalEntry, at| {
        db.append_and_settle_operation(e, &r.key, &r.fingerprint, &out, at, token)
    };
    assert!(apply(&first(&db, &r, token, ExecutionId::generate(), 1)?, 1000).is_err());
    assert!(apply(&first(&db, &r, token, execution, 2)?, 1000).is_err());
    // Schema rejects negative timestamps *after* append and input removal.
    assert!(apply(&event, -1).is_err());
    reserve(&db, &r, token, &InFlight)?;
    let recover = || -> Check<raep_ports::JournalRecovery> {
        Ok(database(&path)?.recover_fixture(r.session.as_str(), 4, 8192, 4, token)?)
    };
    let before: raep_ports::JournalRecovery = recover()?;
    assert_eq!(before.pending_submissions, vec![original]);
    assert!(before.pending_executions.is_empty() && before.entries.is_empty());
    assert_eq!(before.high_water, 0);
    apply(&event, 1000)?;
    let after = recover()?;
    assert_eq!(after.high_water, 1);
    assert_eq!(after.pending_submissions.len(), 0);
    let [pending] = after.pending_executions.as_slice() else {
        return Err("expected one pending execution".into());
    };
    assert_eq!(pending.cursor, event.cursor);
    assert_eq!(after.entries, vec![event]);
    reserve(
        &db,
        &r,
        token,
        &Replayed {
            outcome: Box::new(out),
        },
    )?;
    Ok(())
}

#[test]
fn started_preserves_contract_without_synthesizing_observations() -> Check {
    let dir = tempfile::tempdir()?;
    let db = database(&dir.path().join("db"))?;
    let contract = OperationContractId {
        name: ExtensionName::new("example.status")?,
        version: ContractVersion::new("1")?,
    };
    let mut r = command()?;
    let invocation = |contract| raep_ports::OperationIntent::Invocation { contract };
    r.intent = invocation(contract.clone());
    let token = admit(&db, &r)?;
    r.intent = invocation(OperationContractId {
        version: ContractVersion::new("2")?,
        ..contract.clone()
    });
    reserve(&db, &r, token, &Conflict)?;
    let id = ExecutionId::generate();
    let outcome = Response::Invoked(InvocationOutcome::Started(id.clone()));
    db.settle_operation(&r.session, &r.key, &r.fingerprint, &outcome, 1000, token)?;
    let snapshot = db.recover_fixture(r.session.as_str(), 1, 4096, 1, token)?;
    assert_eq!(snapshot.entries.len(), 0);
    assert_eq!(snapshot.high_water, 0);
    let [run] = snapshot.pending_executions.as_slice() else {
        return Err("missing execution".into());
    };
    assert_eq!(run.contract.as_ref(), Some(&contract));
    assert_eq!(run.execution_id, id);
    assert_eq!(run.cursor, None);
    assert_eq!(run.key, r.key);
    Ok(())
}
