//! Storage witnesses: the runtime's domain rules are the only transition rules.
use std::error::Error as StdError;
use std::process::Command;

use north_runtime::{Change, Delta, Outcome, PrincipalId, ScopeId, State, Usage, recover};

use super::*;

mod scope;

type Check<T = ()> = Result<T, Box<dyn StdError>>;

fn owner() -> Check<Owner> {
    Ok(Owner::new(
        PrincipalId::new("alice")?,
        ScopeId::new("local")?,
    ))
}

fn request(id: &str) -> Check<Submission> {
    Ok(Submission::new(
        None,
        RequestKey::new(id)?,
        Fingerprint::new("fp")?,
        ExecutionId::new(id)?,
    ))
}

#[test]
fn settlement_and_counters_survive_reopen() -> Check {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("state");
    let user = owner()?;
    let job = request("one")?;
    let id = job.execution();
    let db = SqliteStore::open(&path)?;
    let _receipt = db.admit(&user, &job)?;
    let first = db.snapshot(&user, id)?;
    let active = db.change(&user, id, first.revision(), Change::Start)?;
    assert!(matches!(
        db.change(&user, id, first.revision(), Change::Cancel),
        Err(StoreError::Conflict)
    ));
    let text = db.change(
        &user,
        id,
        active.revision(),
        Change::Append(Delta::new("hello")?),
    )?;
    let usage = Usage::new(Some(u64::MAX), Some(0));
    let _committed = db.change(
        &user,
        id,
        text.revision(),
        Change::Settle(Outcome::Completed, usage),
    )?;
    drop(db);
    let db = SqliteStore::open(&path)?;
    assert_eq!(db.admit(&user, &job)?, Admission::Replay(id.clone()));
    let terminal = db.snapshot(&user, id)?;
    assert_eq!(terminal.usage(), usage);
    assert_eq!(terminal.state(), State::Terminal(Outcome::Completed));
    assert_eq!(
        db.next(&user, id, text.cursor())?,
        Some((terminal.cursor(), Observation::Terminal(Outcome::Completed)))
    );
    assert_eq!(db.next(&user, id, terminal.cursor())?, None);
    Ok(())
}

#[test]
fn process_lease_and_crash_recovery() -> Check {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("state");
    let run = |stage: &str| -> Check {
        let status = Command::new(std::env::current_exe()?)
            .arg("north_storage_process_witness")
            .env("NORTH_STORE_TEST_DIR", temp.path())
            .env("NORTH_STORE_TEST_STAGE", stage)
            .status()?;
        assert!(status.success());
        assert!(temp.path().join(stage).exists());
        Ok(())
    };
    let db = SqliteStore::open(&path)?;
    run("contend")?;
    drop(db);
    run("crash")?;
    let db = SqliteStore::open(&path)?;
    let user = owner()?;
    assert!(matches!(
        db.pending(&user, NonZeroUsize::MIN),
        Err(StoreError::Limit)
    ));
    recover(&db, &user, NonZeroUsize::new(2).ok_or("invalid limit")?)?;
    for (key, expected) in [
        ("started", Outcome::Indeterminate),
        ("reserved", Outcome::Cancelled),
    ] {
        let job = request(key)?;
        assert_eq!(
            db.snapshot(&user, job.execution())?.state(),
            State::Terminal(expected)
        );
        assert_eq!(
            db.admit(&user, &job)?,
            Admission::Replay(job.execution().clone())
        );
    }
    Ok(())
}

#[test]
fn north_storage_process_witness() -> Check {
    let Some(directory) = std::env::var_os("NORTH_STORE_TEST_DIR") else {
        return Ok(());
    };
    let directory = std::path::PathBuf::from(directory);
    let path = directory.join("state");
    let stage = std::env::var("NORTH_STORE_TEST_STAGE")?;
    match stage.as_str() {
        "contend" => {
            assert!(matches!(SqliteStore::open(&path), Err(Error::Lease(_))));
            std::fs::File::create_new(directory.join("contend"))?;
        }
        "crash" => {
            let db = SqliteStore::open(&path)?;
            let user = owner()?;
            let job = request("started")?;
            let _receipt = db.admit(&user, &job)?;
            let _receipt = db.admit(&user, &request("reserved")?)?;
            let _committed = db.change(
                &user,
                job.execution(),
                Snapshot::admitted().revision(),
                Change::Start,
            )?;
            std::fs::File::create_new(directory.join("crash"))?;
            // Deliberately bypass Drop on both connection and process lease.
            std::process::exit(0);
        }
        _ => return Err("unknown test stage".into()),
    }
    Ok(())
}

#[test]
fn incompatible_schema_fails_closed() -> Check {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("state");
    drop(SqliteStore::open(&path)?);
    Connection::open(&path)?.execute_batch("DROP TABLE observations;")?;
    assert!(matches!(SqliteStore::open(&path), Err(Error::Incompatible)));
    Ok(())
}

#[test]
fn failure_of_observation_rolls_back_dispatch() -> Check {
    let temp = tempfile::tempdir()?;
    let db = SqliteStore::open(&temp.path().join("state"))?;
    let user = owner()?;
    let job = request("job")?;
    let _receipt = db.admit(&user, &job)?;
    db.connection
        .lock()
        .map_err(|_| "poisoned")?
        .execute_batch(
            "CREATE TEMP TRIGGER fail BEFORE INSERT ON observations
         BEGIN SELECT RAISE(ABORT,'forced failure'); END;",
        )?;
    let first = Snapshot::admitted();
    assert!(matches!(
        db.change(&user, job.execution(), first.revision(), Change::Start),
        Err(StoreError::Backend(_))
    ));
    assert_eq!(db.snapshot(&user, job.execution())?, first);
    Ok(())
}

#[path = "../../../north-runtime/tests/contract/mod.rs"]
mod contract;

#[test]
fn public_contract() -> Check {
    let temp = tempfile::tempdir()?;
    let db = SqliteStore::open(&temp.path().join("state"))?;
    contract::assert_store_contract(&db)
}

#[test]
fn competing_start_claims_have_one_winner() -> Check {
    let temp = tempfile::tempdir()?;
    let db = SqliteStore::open(&temp.path().join("state"))?;
    let user = owner()?;
    let job = request("race")?;
    let _receipt = db.admit(&user, &job)?;
    let barrier = std::sync::Barrier::new(2);
    let start = || {
        barrier.wait();
        db.change(
            &user,
            job.execution(),
            Snapshot::admitted().revision(),
            Change::Start,
        )
    };
    let (first, second) = std::thread::scope(|scope| {
        let worker = scope.spawn(start);
        (start(), worker.join())
    });
    let second = second.map_err(|_| "competitor failed")?;
    assert!(matches!(
        (first, second),
        (Ok(_), Err(StoreError::Conflict)) | (Err(StoreError::Conflict), Ok(_))
    ));
    assert_eq!(
        db.snapshot(&user, job.execution())?.cursor(),
        Cursor::new(1)
    );
    Ok(())
}

#[test]
fn storage_ceiling_applies_on_every_open() -> Check {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("state");
    for _ in 0..2 {
        let db = SqliteStore::open(&path)?;
        let connection = db.connection.lock().map_err(|_| "poisoned")?;
        let page: u32 = connection.query_row("PRAGMA page_size", [], |r| r.get(0))?;
        let count: u32 = connection.query_row("PRAGMA max_page_count", [], |r| r.get(0))?;
        assert_eq!(page.checked_mul(count), Some(268_435_456));
        let durability: i32 = connection.query_row("PRAGMA synchronous", [], |r| r.get(0))?;
        assert_eq!(durability, 3);
    }
    Ok(())
}

#[test]
fn damaged_tail_is_not_settled_or_exposed_to_another_scope() -> Check {
    let temp = tempfile::tempdir()?;
    let db = SqliteStore::open(&temp.path().join("state"))?;
    let user = owner()?;
    let neighbor = Owner::new(user.principal().clone(), ScopeId::new("other")?);
    let job = request("same")?;
    for scope in [&user, &neighbor] {
        let _receipt = db.admit(scope, &job)?;
        let _active = db.change(
            scope,
            job.execution(),
            Snapshot::admitted().revision(),
            Change::Start,
        )?;
    }
    db.connection.lock().map_err(|_| "poisoned")?.execute(
        "DELETE FROM observations WHERE principal=? AND scope=?",
        params![user.principal().as_str(), user.scope().as_str()],
    )?;
    assert!(matches!(
        recover(&db, &user, NonZeroUsize::MIN),
        Err(StoreError::Corrupt)
    ));
    recover(&db, &neighbor, NonZeroUsize::MIN)?;
    assert_eq!(
        db.snapshot(&neighbor, job.execution())?.state(),
        State::Terminal(Outcome::Indeterminate)
    );
    Ok(())
}

#[test]
fn receipt_does_not_reserve_the_database_writer() -> Check {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("state");
    let db = SqliteStore::open(&path)?;
    let user = owner()?;
    let job = request("existing")?;
    let _receipt = db.admit(&user, &job)?;
    // A competing write reservation permits read snapshots but not BEGIN IMMEDIATE.
    let mut other = Connection::open(&path)?;
    let _writer = other.transaction_with_behavior(TransactionBehavior::Immediate)?;
    assert_eq!(db.receipt(&user, &job)?, Some(job.execution().clone()));
    assert_eq!(db.receipt(&user, &request("unseen")?)?, None);
    Ok(())
}
