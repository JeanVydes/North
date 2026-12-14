//! Combined-fixture eligibility and stream ownership. No synthetic session
//! bootstrap on this path, including after a prior acquisition or release.
use super::{Journal, SqliteStore, bridge};
use crate::store::bridge_schema;
use north_runtime::{Fingerprint, Owner, PrincipalId, RequestKey, ScopeId, SessionId, Store};
use std::sync::Arc;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn owner(scope: &str) -> Check<Owner> {
    Ok(Owner::new(PrincipalId::new("alice")?, ScopeId::new(scope)?))
}

fn register(store: &SqliteStore, user: &Owner, id: &SessionId) -> Check {
    let created = store.create(
        user,
        &RequestKey::new("create")?,
        &Fingerprint::new("create-fp")?,
        id,
    )?;
    assert_eq!(&created, id);
    Ok(())
}

#[test]
fn acquire_only_registered_stream_and_never_retire_it() -> Check {
    let root = tempfile::tempdir()?;
    let path = root.path().join("combined");
    let db = Arc::new(bridge_schema::open(&path, bridge::DDL)?);
    let user = owner("work")?;
    let journal = Journal::shared(Arc::clone(&db), user.clone(), [9; 32]);
    let id = SessionId::new("session")?;
    let session = id.as_str();
    assert!(journal.acquire(session, "test", 10).is_err());
    register(&db, &user, &id)?;
    let foreign = Journal::shared(Arc::clone(&db), owner("other")?, [9; 32]);
    assert!(foreign.acquire(session, "test", 10).is_err());
    drop(foreign);
    let lease = journal.acquire(session, "test", 10)?;
    let stream = journal.stream(session, lease.fencing_token)?;
    assert!(db.close(&user, &id).is_err());
    assert!(journal.remove(session, lease.fencing_token).is_err());
    journal.release(&lease)?;
    drop(db);
    assert!(matches!(
        bridge_schema::open(&path, bridge::DDL),
        Err(crate::store::Error::Lease(_))
    ));
    drop(journal);
    let db = Arc::new(bridge_schema::open(&path, bridge::DDL)?);
    register(&db, &user, &id)?;
    let journal = Journal::shared(db, user, [9; 32]);
    let renewed = journal.acquire(session, "next", 10)?;
    assert!(renewed.fencing_token > lease.fencing_token);
    assert_eq!(journal.stream(session, renewed.fencing_token)?, stream);
    Ok(())
}

#[test]
fn successful_recovery_advances_generation_even_on_same_fence() -> Check {
    let root = tempfile::tempdir()?;
    let db = Arc::new(bridge_schema::open(&root.path().join("db"), bridge::DDL)?);
    let user = owner("work")?;
    let id = SessionId::new("session")?;
    register(&db, &user, &id)?;
    let session = id.as_str();
    let journal = Journal::shared(Arc::clone(&db), user, [9; 32]);
    let generation = || -> Check<i64> {
        let connection = db.connection.lock().map_err(|_| "poisoned")?;
        Ok(
            connection.query_row("SELECT generation FROM bridge_sessions", [], |row| {
                row.get(0)
            })?,
        )
    };
    let lease = journal.acquire(session, "test", 10)?;
    let token = lease.fencing_token;
    let stream = journal.stream(session, token)?;
    assert_eq!(generation()?, 0);
    assert!(journal.recover_fixture(session, 1, 4096, 1, 0).is_err());
    assert_eq!(generation()?, 0);
    assert_eq!(
        journal.recover_fixture(session, 1, 4096, 1, token)?.stream,
        stream
    );
    assert_eq!(generation()?, 1);
    assert_eq!(journal.acquire(session, "test", 10)?.fencing_token, token);
    assert_eq!(generation()?, 1);
    assert_eq!(
        journal.recover_fixture(session, 1, 4096, 1, token)?.stream,
        stream
    );
    assert_eq!(generation()?, 2);
    Ok(())
}

#[test]
fn an_unrelated_persisted_stream_cannot_be_adopted_or_silently_repaired() -> Check {
    let root = tempfile::tempdir()?;
    let db = Arc::new(bridge_schema::open(&root.path().join("db"), bridge::DDL)?);
    let user = owner("work")?;
    let id = SessionId::new("session")?;
    register(&db, &user, &id)?;
    let session = id.as_str();
    let journal = Journal::shared(Arc::clone(&db), user, [9; 32]);
    let lease = journal.acquire(session, "test", 10)?;
    let token = lease.fencing_token;
    let other = raep_types::StreamId::generate();
    let changed = db
        .connection
        .lock()
        .map_err(|_| "poisoned")?
        .execute("UPDATE resources SET stream=?", [other.as_str()])?;
    assert_eq!(changed, 1);
    assert!(journal.stream(session, token).is_err());
    assert!(journal.recover_fixture(session, 1, 4096, 1, token).is_err());
    assert!(journal.acquire(session, "test", 20).is_err());
    let actual: (String, i64) = db.connection.lock().map_err(|_| "poisoned")?.query_row(
        "SELECT stream,deadline FROM resources",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(actual.0, other.as_str());
    assert_eq!(actual.1, lease.expires_at_millis);
    Ok(())
}
