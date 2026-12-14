//! Decision 0006: isolated SQLite ordering witness, not a RAEP journal.
//! One session ID deliberately collides across owners and scopes. Two handles
//! represent paused work and a recovering writer; logical time never sleeps.

use north_runtime::{
    ExecutionId, Fingerprint, Owner, PrincipalId, RequestKey, ScopeId, SessionId, Submission,
};
use rusqlite::{Connection, OptionalExtension};
#[path = "recovery_bridge/transactions.rs"]
mod transactions;
use std::error::Error;
use transactions::{
    HOST, Target, Tick, Ticket, acquire, consume, create, migrate, namespace, recover, reserve,
};

type Check = Result<(), Box<dyn Error>>;

fn proposal(key: &str, fp: &str, id: &str) -> Result<Submission, Box<dyn Error>> {
    Ok(Submission::new(
        Some(SessionId::new("s")?),
        RequestKey::new(key)?,
        Fingerprint::new(fp)?,
        ExecutionId::new(id)?,
    ))
}

// Inspect both tables independently, including orphan rows and exact IDs.
fn check(
    db: &Connection,
    owner: &Target,
    request: &Submission,
    phase: &str,
    expected: Option<&ExecutionId>,
) -> Check {
    let [p, s, id] = namespace(owner);
    let args = [p, s, id, request.key().as_str()];
    let marker: (String, Option<String>) = db.query_row(
        "SELECT phase,execution FROM fixture_marker WHERE principal=? AND scope=? AND session=? AND request=?",
        args, |r| Ok((r.get(0)?, r.get(1)?)))?;
    let receipt: Option<String> = db.query_row(
        "SELECT execution FROM executions WHERE principal=? AND scope=? AND session=? AND request=?",
        args, |r| r.get(0)).optional()?;
    assert_eq!(marker.0, phase);
    assert_eq!(marker.1, receipt);
    assert_eq!(receipt.as_deref(), expected.map(ExecutionId::as_str));
    Ok(())
}

fn target(principal: &str, scope: &str, session: &str) -> Result<Target, Box<dyn Error>> {
    Ok(Target {
        owner: Owner::new(PrincipalId::new(principal)?, ScopeId::new(scope)?),
        session: SessionId::new(session)?,
    })
}

fn setup() -> Result<(tempfile::TempDir, Connection, Target), Box<dyn Error>> {
    let root = tempfile::tempdir()?;
    let mut db = Connection::open(root.path().join("fixture.db"))?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA user_version=1;")?;
    db.execute_batch(HOST)?;
    db.execute_batch("INSERT INTO sessions VALUES('old','scope','s','create','fp',0)")?;
    migrate(&mut db)?;
    assert!(migrate(&mut db).is_err());
    let owner = target("alice", "scope", "s")?;
    create(&mut db, &owner)?;
    Ok((root, db, owner))
}

#[test]
fn renewal_expiry_reopen_and_namespace() -> Check {
    let (root, db, owner) = setup()?;
    let a = PrincipalId::new("daemon-a")?;
    let b = PrincipalId::new("daemon-b")?;
    let legacy = target("old", "scope", "s")?;
    assert_eq!(acquire(&db, &legacy, &a, Tick(1))?, None);
    let first = acquire(&db, &owner, &a, Tick(1))?.ok_or("first lease")?;
    let request = proposal("k", "same", "x")?;
    assert_eq!(reserve(&db, &owner, first, Tick(2), &request)?, 1);
    assert_eq!(acquire(&db, &owner, &a, Tick(7))?, Some(first));
    drop(db);
    let mut db = Connection::open(root.path().join("fixture.db"))?;
    db.execute_batch("PRAGMA foreign_keys=ON;")?;
    assert_eq!(acquire(&db, &owner, &b, Tick(16))?, None);
    assert_eq!(consume(&mut db, &owner, first, Tick(17), &request)?, 0);
    let next = acquire(&db, &owner, &b, Tick(17))?.ok_or("new lease")?;
    assert!(next.fence > first.fence);
    assert_eq!(consume(&mut db, &owner, first, Tick(18), &request)?, 0);
    assert_eq!(recover(&mut db, &owner, first, Tick(18))?, 0);
    check(&db, &owner, &request, "fresh", None)?;
    assert_eq!(recover(&mut db, &owner, next, Tick(18))?, 1);
    check(&db, &owner, &request, "sealed", None)?;
    let current = acquire(&db, &owner, &b, Tick(19))?.ok_or("renewal")?;
    assert_eq!(reserve(&db, &owner, current, Tick(19), &request)?, 0);
    assert_eq!(consume(&mut db, &owner, current, Tick(19), &request)?, 0);
    Ok(())
}

#[test]
fn same_fence_reload_serializes_against_paused_and_consumed_work() -> Check {
    let (root, mut db, owner) = setup()?;
    let mut peer = Connection::open(root.path().join("fixture.db"))?;
    peer.execute_batch("PRAGMA foreign_keys=ON;")?;
    let holder = PrincipalId::new("daemon")?;
    let old = acquire(&db, &owner, &holder, Tick(1))?.ok_or("lease")?;
    let pending = proposal("paused", "same", "x")?;
    let won = proposal("accepted", "same", "y")?;
    assert_eq!(reserve(&db, &owner, old, Tick(2), &pending)?, 1);
    assert_eq!(reserve(&db, &owner, old, Tick(2), &won)?, 1);
    assert_eq!(consume(&mut db, &owner, old, Tick(3), &won)?, 1);
    assert_eq!(recover(&mut peer, &owner, old, Tick(4))?, 1);
    let next = acquire(&db, &owner, &holder, Tick(5))?.ok_or("renewal")?;
    assert_eq!(next.fence, old.fence);
    assert!(next.generation > old.generation);
    for key in [&pending, &won] {
        assert_eq!(consume(&mut db, &owner, old, Tick(5), key)?, 0);
        assert_eq!(consume(&mut db, &owner, next, Tick(5), key)?, 0);
    }
    let fresh = proposal("new", "same", "z")?;
    assert_eq!(reserve(&db, &owner, next, Tick(5), &fresh)?, 1);
    assert_eq!(consume(&mut db, &owner, old, Tick(5), &fresh)?, 0);
    assert_eq!(consume(&mut db, &owner, next, Tick(5), &fresh)?, 1);
    check(&peer, &owner, &pending, "sealed", None)?;
    check(&peer, &owner, &won, "consumed", Some(won.execution()))?;
    check(&peer, &owner, &fresh, "consumed", Some(fresh.execution()))?;
    Ok(())
}

#[test]
fn changed_fingerprint_and_insert_failure_never_consume() -> Check {
    let (_root, mut db, owner) = setup()?;
    let holder = PrincipalId::new("daemon")?;
    let ticket = acquire(&db, &owner, &holder, Tick(1))?.ok_or("lease")?;
    let request = proposal("a", "same", "x")?;
    assert_eq!(reserve(&db, &owner, ticket, Tick(2), &request)?, 1);
    let changed = proposal("a", "other", "x")?;
    assert_eq!(consume(&mut db, &owner, ticket, Tick(2), &changed)?, 0);
    assert_eq!(consume(&mut db, &owner, ticket, Tick(2), &request)?, 1);
    let collision = proposal("b", "same", "x")?;
    assert_eq!(reserve(&db, &owner, ticket, Tick(3), &collision)?, 1);
    let error = consume(&mut db, &owner, ticket, Tick(3), &collision).unwrap_err();
    assert_eq!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::ConstraintViolation)
    );
    check(&db, &owner, &collision, "fresh", None)?;
    check(&db, &owner, &request, "consumed", Some(request.execution()))?;
    Ok(())
}

#[test]
fn equal_numbers_and_identical_input_do_not_transfer_authority() -> Check {
    let (_root, mut db, owner) = setup()?;
    let holder = PrincipalId::new("daemon")?;
    let ticket = acquire(&db, &owner, &holder, Tick(1))?.ok_or("lease")?;
    let request = proposal("a", "same", "x")?;
    assert_eq!(reserve(&db, &owner, ticket, Tick(2), &request)?, 1);
    for other in [
        target("bob", "scope", "s")?,
        target("alice", "different", "s")?,
        target("alice", "scope", "another")?,
    ] {
        create(&mut db, &other)?;
        let genuine = acquire(&db, &other, &holder, Tick(2))?.ok_or("other lease")?;
        assert_eq!(
            (genuine.fence, genuine.generation),
            (ticket.fence, ticket.generation)
        );
        let candidate = Submission::new(
            Some(other.session.clone()),
            request.key().clone(),
            request.fingerprint().clone(),
            ExecutionId::new("y")?,
        );
        assert_eq!(reserve(&db, &other, ticket, Tick(2), &candidate)?, 0);
        assert_eq!(reserve(&db, &other, genuine, Tick(2), &candidate)?, 1);
        assert_eq!(consume(&mut db, &other, ticket, Tick(2), &candidate)?, 0);
        assert_eq!(recover(&mut db, &other, ticket, Tick(2))?, 0);
        assert_eq!(consume(&mut db, &owner, genuine, Tick(2), &request)?, 0);
        assert_eq!(recover(&mut db, &owner, genuine, Tick(2))?, 0);
        check(&db, &other, &candidate, "fresh", None)?;
        assert_eq!(consume(&mut db, &other, genuine, Tick(2), &candidate)?, 1);
        check(
            &db,
            &other,
            &candidate,
            "consumed",
            Some(candidate.execution()),
        )?;
    }
    check(&db, &owner, &request, "fresh", None)?;
    assert_eq!(consume(&mut db, &owner, ticket, Tick(3), &request)?, 1);
    Ok(())
}

#[test]
fn exact_holder_required_even_with_matching_ticket_numbers() -> Check {
    let (_root, mut db, owner) = setup()?;
    let holder = PrincipalId::new("daemon")?;
    let other = PrincipalId::new("other")?;
    let ticket = acquire(&db, &owner, &holder, Tick(1))?.ok_or("lease")?;
    let wrong = Ticket {
        holder: &other,
        ..ticket
    };
    let request = proposal("a", "same", "x")?;
    assert_eq!(reserve(&db, &owner, wrong, Tick(2), &request)?, 0);
    assert_eq!(reserve(&db, &owner, ticket, Tick(2), &request)?, 1);
    assert_eq!(consume(&mut db, &owner, wrong, Tick(3), &request)?, 0);
    assert_eq!(recover(&mut db, &owner, wrong, Tick(3))?, 0);
    check(&db, &owner, &request, "fresh", None)?;
    assert_eq!(consume(&mut db, &owner, ticket, Tick(4), &request)?, 1);
    Ok(())
}
