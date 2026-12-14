//! Visibility of the host projection is narrower than internal recovery access.
use super::*;

fn bound(db: &SqliteStore) -> Check<(Owner, SessionId, ExecutionId)> {
    let user = owner()?;
    let session = SessionId::new("open")?;
    db.create(
        &user,
        &RequestKey::new("create")?,
        &Fingerprint::new("session")?,
        &session,
    )?;
    let id = ExecutionId::new("bound")?;
    let job = Submission::new(
        Some(session.clone()),
        RequestKey::new("one")?,
        Fingerprint::new("fp")?,
        id.clone(),
    );
    let _bound = db.admit(&user, &job)?;
    Ok((user, session, id))
}

#[test]
fn only_an_exact_owned_open_parent_exposes_a_snapshot() -> Check {
    let temp = tempfile::tempdir()?;
    let db = SqliteStore::open(&temp.path().join("state"))?;
    let (user, session, id) = bound(&db)?;
    let ungrouped = request("ungrouped")?;
    let _embedded = db.admit(&user, &ungrouped)?;
    for (caller, target) in [
        (
            Owner::new(PrincipalId::new("other")?, user.scope().clone()),
            &id,
        ),
        (
            Owner::new(user.principal().clone(), ScopeId::new("different")?),
            &id,
        ),
        (user.clone(), ungrouped.execution()),
        (user.clone(), &ExecutionId::new("unknown")?),
    ] {
        assert!(matches!(
            db.open_session_snapshot(&caller, target),
            Err(StoreError::Missing)
        ));
    }
    assert_eq!(db.open_session_snapshot(&user, &id)?, Snapshot::admitted());
    let cancelled = db.change(&user, &id, Snapshot::admitted().revision(), Change::Cancel)?;
    assert_eq!(cancelled.state(), State::Terminal(Outcome::Cancelled));
    assert_eq!(db.open_session_snapshot(&user, &id)?, cancelled);
    db.close(&user, &session)?;
    assert!(matches!(
        db.open_session_snapshot(&user, &id),
        Err(StoreError::Missing)
    ));
    assert_eq!(db.snapshot(&user, &id)?, cancelled);
    Ok(())
}

#[test]
fn projection_is_read_only_and_preserves_observation_position() -> Check {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("state");
    let db = SqliteStore::open(&path)?;
    let (user, _, id) = bound(&db)?;
    let start = db.change(&user, &id, Snapshot::admitted().revision(), Change::Start)?;
    let current = db.change(
        &user,
        &id,
        start.revision(),
        Change::Append(Delta::new("private")?),
    )?;
    let mut other = Connection::open(&path)?;
    let _writer = other.transaction_with_behavior(TransactionBehavior::Immediate)?;
    assert_eq!(db.open_session_snapshot(&user, &id)?, current);
    assert_eq!(db.snapshot(&user, &id)?, current);
    assert_eq!(db.next(&user, &id, current.cursor())?, None);
    Ok(())
}
