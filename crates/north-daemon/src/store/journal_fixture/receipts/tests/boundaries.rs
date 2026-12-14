//! Negative oracles for operation lookup, insertion and typed capacity.
use super::*;
use raep_types::{ContractVersion, ExtensionName, OperationContractId};

#[test]
fn a_wrong_first_session_cannot_occupy_another_key() -> Check {
    let dir = tempfile::tempdir()?;
    let db = database(&dir.path().join("db"))?;
    let request = command()?;
    let mut wrong = request.clone();
    wrong.session = SessionId::generate();
    let foreign = db
        .acquire(wrong.session.as_str(), "wrong", 10)?
        .fencing_token;
    reserve(&db, &wrong, foreign, &Conflict)?;
    let token = db
        .acquire(request.session.as_str(), "right", 10)?
        .fencing_token;
    reserve(&db, &request, token, &Reserved)?;
    reserve(&db, &wrong, foreign, &Conflict)?;
    Ok(())
}

#[test]
fn over_budget_negotiation_leaves_the_key_free() -> Check {
    let dir = tempfile::tempdir()?;
    let db = database(&dir.path().join("db"))?;
    let mut request = submission("control".into())?;
    let token = db
        .acquire(request.session.as_str(), "holder", 10)?
        .fencing_token;
    let OperationIntent::Submission { negotiated, .. } = &mut request.intent else {
        return Err("expected submission".into());
    };
    for id in 0..6000 {
        assert!(
            negotiated.insert_extension(ExtensionName::new(format!("fixture.capability{id}"))?)
        );
    }
    assert!(matches!(
        db.reserve_operation(&request, token),
        Err(DurableStorageError::Capacity { .. })
    ));
    request.intent = submission("bounded".into())?.intent;
    reserve(&db, &request, token, &Reserved)?;
    Ok(())
}

#[test]
fn invocation_cannot_fall_back_to_command() -> Check {
    let dir = tempfile::tempdir()?;
    let db = database(&dir.path().join("db"))?;
    let request = command()?;
    let token = db
        .acquire(request.session.as_str(), "holder", 10)?
        .fencing_token;
    let invocation = OperationReservation {
        intent: OperationIntent::Invocation {
            contract: OperationContractId {
                name: ExtensionName::new("test.query")?,
                version: ContractVersion::new("1")?,
            },
        },
        ..request.clone()
    };
    reserve(&db, &invocation, token, &Reserved)?;
    reserve(&db, &request, token, &Conflict)?;
    assert!(
        db.settle_operation(
            &request.session,
            &request.key,
            &request.fingerprint,
            &Response::Closed(request.session.clone()),
            1000,
            token
        )
        .is_err()
    );
    reserve(&db, &invocation, token, &InFlight)?;
    Ok(())
}

#[test]
fn seeded_terminal_remains_replayable_at_saturation_until_strict_expiry() -> Check {
    let dir = tempfile::tempdir()?;
    let db = database(&dir.path().join("db"))?;
    let mut request = command()?;
    let token = db
        .acquire(request.session.as_str(), "holder", 10)?
        .fencing_token;
    reserve(&db, &request, token, &Reserved)?;
    // Seed an exact typed outcome solely to exercise the lookup path.
    // Settlement and interaction claims are not tested here.
    let reply = Response::Closed(request.session.clone());
    db.fenced(&request.session, token, |tx| {
        assert_eq!(
            tx.execute(
                "UPDATE operations SET state='terminal',outcome=?,recorded_at=1 WHERE op_key=?",
                params![
                    codec::encode_record(&reply)?,
                    codec::encode_record(&request.key)?
                ]
            )
            .map_err(|e| sql(&e))?,
            1
        );
        Ok(())
    })?;
    request.allow_effect = false;
    request.now_millis = 101;
    request.retry_with_stable_key = true;
    reserve(
        &db,
        &request,
        token,
        &Replayed {
            outcome: Box::new(reply),
        },
    )?;
    request.fingerprint = Fingerprint::new([9; 32]);
    reserve(&db, &request, token, &Conflict)?;
    request.now_millis = 102;
    reserve(&db, &request, token, &EffectLimit)?;
    request.allow_effect = true;
    reserve(&db, &request, token, &Reserved)?;
    reserve(&db, &request, token, &InFlight)?;
    Ok(())
}
