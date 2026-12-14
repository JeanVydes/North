//! Actual file-backed SQLite; deterministic lease time; no provider or daemon.

use super::*;
use north_runtime::{PrincipalId, ScopeId};
use raep_ports::OwnershipLease;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn fixture(path: &Path, principal: &str, scope: &str) -> Check<Journal> {
    let owner = Owner::new(PrincipalId::new(principal)?, ScopeId::new(scope)?);
    Ok(Journal::open(path, owner)?)
}

fn stale<T>(result: ResultOf<T>, expected: u64) {
    assert!(
        matches!(result.err(), Some(DurableStorageError::StaleOwner { fencing_token }) if fencing_token == expected)
    );
}

#[test]
fn renew_expire_reopen_and_retire_are_distinct() -> Check {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("journal");
    let first = fixture(&path, "alice", "scope")?;
    let resource = "suite:synthetic-session";
    first.advance_to(WallMillis(10))?;
    let lease = first.acquire(resource, "first", 10)?;
    let token = lease.fencing_token;
    let stream = first.stream(resource, token)?;
    first.advance_to(WallMillis(19))?;
    let renewed = first.acquire(resource, "first", 10)?;
    assert_eq!(renewed.fencing_token, token);
    assert_eq!(renewed.expires_at_millis, 29);
    drop(first);
    let db = fixture(&path, "alice", "scope")?;
    db.advance_to(WallMillis(28))?;
    assert_eq!(
        db.acquire(resource, "other", 10),
        Err(DurableStorageError::LeaseHeld)
    );
    db.advance_to(WallMillis(29))?;
    stale(db.remove(resource, token), token);
    assert!(db.advance_to(WallMillis(20)).is_err());
    stale(db.stream(resource, token), token);
    let second = db.acquire(resource, "second", 10)?;
    assert!(second.fencing_token > token);
    stale(db.release(&lease), token);
    stale(db.remove(resource, token), token);
    assert_eq!(db.stream(resource, second.fencing_token)?, stream);
    db.remove(resource, second.fencing_token)?;
    assert_ne!(db.stream(resource, second.fencing_token)?, stream);
    db.release(&second)?;
    stale(
        db.stream(resource, second.fencing_token),
        second.fencing_token,
    );
    drop(db);
    let reopened = fixture(&path, "alice", "scope")?;
    assert!(reopened.acquire(resource, "second", 10)?.fencing_token > second.fencing_token);
    Ok(())
}

#[test]
fn same_resource_cannot_transfer_a_fence_between_bindings() -> Check {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("journal");
    let one = fixture(&path, "alice", "scope")?;
    let lease = one.acquire("s", "writer", 30)?;
    let stream = one.stream("s", lease.fencing_token)?;
    for db in [
        fixture(&path, "bob", "scope")?,
        fixture(&path, "alice", "other")?,
    ] {
        let local = db.acquire("s", "writer", 30)?;
        assert_ne!(local.fencing_token, lease.fencing_token);
        let original = db.stream("s", local.fencing_token)?;
        assert_ne!(original, stream);
        stale(db.remove("s", lease.fencing_token), lease.fencing_token);
        stale(db.release(&lease), lease.fencing_token);
        stale(one.remove("s", local.fencing_token), local.fencing_token);
        assert_eq!(db.stream("s", local.fencing_token)?, original);
    }
    let another = one.acquire("other", "writer", 30)?;
    stale(
        one.remove("s", another.fencing_token),
        another.fencing_token,
    );
    let wrong = OwnershipLease {
        owner: "other".into(),
        ..lease.clone()
    };
    stale(one.release(&wrong), lease.fencing_token);
    assert_eq!(one.stream("s", lease.fencing_token)?, stream);
    Ok(())
}

#[test]
fn two_descriptions_and_rollback_never_publish_partial_retirement() -> Check {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("journal");
    let first = fixture(&path, "user", "scope")?;
    let second = fixture(&path, "user", "scope")?;
    let id = SessionId::generate();
    let key = id.as_str();
    let lease = first.acquire(key, "writer", 10)?;
    let token = lease.fencing_token;
    let stream = first.stream(key, token)?;
    let result: ResultOf<()> = first.fenced(&id, token, |tx| {
        tx.execute(
            "UPDATE resources SET stream=NULL WHERE principal=? AND scope=? AND session=?",
            first.key(&id),
        )
        .map_err(|error| sql(&error))?;
        Err(invalid("simulated abort"))
    });
    assert!(result.is_err());
    assert_eq!(second.stream(key, token)?, stream);
    second.release(&lease)?;
    let next = second.acquire(key, "writer", 10)?;
    assert!(next.fencing_token > token);
    stale(first.remove(key, token), token);
    assert_eq!(second.stream(key, next.fencing_token)?, stream);
    Ok(())
}

#[test]
fn bad_inputs_and_clock_or_generation_exhaustion_fail_closed() -> Check {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("journal");
    let db = fixture(&path, "user", "scope")?;
    assert!(db.acquire("", "writer", 1).is_err());
    assert!(db.acquire(&"x".repeat(129), "writer", 1).is_err());
    assert!(db.acquire("resource", "", 1).is_err());
    assert!(db.acquire("resource", "writer", 0).is_err());
    db.advance_to(WallMillis(1))?;
    assert!(db.acquire("resource", "writer", i64::MAX).is_err());
    let lease = db.acquire("resource", "writer", 10)?;
    db.write(|tx, _| {
        tx.execute("UPDATE clock SET last_token=?", [i64::MAX])
            .map_err(|error| sql(&error))?;
        Ok(())
    })?;
    assert!(db.acquire("another", "writer", 10).is_err());
    assert_eq!(db.acquire("resource", "writer", 10)?, lease);
    Ok(())
}

#[test]
fn capacity_never_discards_streams_or_breaks_renewal() -> Check {
    let dir = tempfile::tempdir()?;
    let db = fixture(&dir.path().join("journal"), "user", "scope")?;
    let held = db.acquire("keep", "writer", 1)?;
    let stream = db.stream("keep", held.fencing_token)?;
    for index in 1..lease::MAX_RESOURCES {
        db.acquire(&format!("temp-{index}"), "writer", 1)?;
    }
    assert!(matches!(
        db.acquire("extra", "writer", 1),
        Err(DurableStorageError::Capacity { .. })
    ));
    let renewed = db.acquire("keep", "writer", 10)?;
    assert_eq!(held.fencing_token, renewed.fencing_token);
    db.advance_to(WallMillis(1))?;
    db.acquire("extra", "writer", 10)?;
    assert_eq!(db.stream("keep", renewed.fencing_token)?, stream);
    Ok(())
}

#[test]
fn host_and_partial_schemas_cannot_be_adopted() -> Check {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("host");
    let host = super::super::SqliteStore::open(&path)?;
    drop(host);
    assert!(matches!(
        schema::open(&path),
        Err(DurableStorageError::Integrity(_))
    ));
    let _unchanged = super::super::SqliteStore::open(&path)?;
    let path = dir.path().join("partial");
    let db = fixture(&path, "user", "scope")?;
    db.write(|tx, _| {
        tx.execute("DROP TABLE resources", [])
            .map_err(|error| sql(&error))?;
        Ok(())
    })?;
    drop(db);
    assert!(matches!(
        schema::open(&path),
        Err(DurableStorageError::Integrity(_))
    ));
    Ok(())
}

#[test]
fn retiring_and_reclaiming_a_row_never_recycles_the_fence() -> Check {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("journal");
    let one = fixture(&path, "user", "scope")?;
    let lease = one.acquire("reusable", "first", 10)?;
    let old = one.stream("reusable", lease.fencing_token)?;
    one.remove("reusable", lease.fencing_token)?;
    one.release(&lease)?;
    // Reserve an unrelated resource, reclaiming the released empty row.
    let other = one.acquire("unrelated", "first", 10)?;
    drop(one);
    let reopened = fixture(&path, "user", "scope")?;
    let renewed = reopened.acquire("reusable", "first", 10)?;
    assert!(renewed.fencing_token > other.fencing_token);
    assert!(other.fencing_token > lease.fencing_token);
    stale(reopened.release(&lease), lease.fencing_token);
    assert_ne!(reopened.stream("reusable", renewed.fencing_token)?, old);
    Ok(())
}

#[test]
fn regressed_floor_cannot_renew_overwrite_or_prune_the_last_witness() -> Check {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("journal");
    let db = fixture(&path, "alice", "scope")?;
    let first = db.acquire("s", "original", 10)?;
    assert_eq!(first.fencing_token, 1);
    let external = Connection::open(&path)?;
    db.advance_to(WallMillis(10))?;
    external.execute("UPDATE clock SET last_token=0", [])?;
    // Replacing the same row would not trip UNIQUE; creating a different
    // resource would first evict the expired, stream-less witness.
    for key in ["s", "another"] {
        assert!(matches!(
            db.acquire(key, "next", 10),
            Err(DurableStorageError::Integrity(_))
        ));
    }
    let unchanged: bool = external.query_row(
        "SELECT count(*)=1 AND min(principal='alice' AND scope='scope' AND session='s' AND holder='original'
          AND deadline=10 AND token=1 AND stream IS NULL) FROM resources",
        [],
        |row| row.get(0),
    )?;
    assert!(unchanged);
    assert!(matches!(
        schema::open(&path),
        Err(DurableStorageError::Integrity(_))
    ));
    Ok(())
}

#[test]
fn malformed_stream_and_missing_clock_do_not_trigger_reinitialization() -> Check {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("journal");
    let db = fixture(&path, "alice", "scope")?;
    let lease = db.acquire("s", "original", 10)?;
    db.stream("s", lease.fencing_token)?;
    let external = Connection::open(&path)?;
    external.execute("UPDATE resources SET stream=''", [])?;
    assert!(matches!(
        db.stream("s", lease.fencing_token),
        Err(DurableStorageError::Integrity(_))
    ));
    external.execute("DELETE FROM clock", [])?;
    assert!(matches!(
        db.acquire("s", "original", 10),
        Err(DurableStorageError::Integrity(_))
    ));
    assert!(matches!(
        schema::open(&path),
        Err(DurableStorageError::Integrity(_))
    ));
    let unchanged: bool = external.query_row(
        "SELECT stream='' AND NOT EXISTS(SELECT 1 FROM clock) FROM resources",
        [],
        |row| row.get(0),
    )?;
    assert!(unchanged);
    Ok(())
}
