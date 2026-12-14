//! Storage witnesses: the runtime's domain rules are the only transition rules.
use std::error::Error as StdError;
use std::process::Command;

use norte as scenario_sdk;
use north_runtime::{Change, Outcome, PrincipalId, ScopeId, State, Store, recover};

use super::*;
#[cfg(all(target_os = "linux", feature = "seaorm-sqlite"))]
mod compatibility;
mod native;
mod receipts;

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

#[tokio::test]
async fn process_lease_and_crash_recovery() -> Check {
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
        db.pending(&user, NonZeroUsize::MIN).await,
        Err(StoreError::Limit)
    ));
    receipts::check(&db, &user).await?;
    recover(&db, &user, NonZeroUsize::new(4).ok_or("invalid limit")?).await?;
    for (key, expected) in [
        ("started", Outcome::Indeterminate),
        ("reserved", Outcome::Cancelled),
    ] {
        for job in [
            request(key)?,
            receipts::proposal(key, "fp", &format!("execution-{key}"))?,
        ] {
            assert_eq!(
                db.snapshot(&user, job.execution()).await?.state(),
                State::Terminal(expected)
            );
            assert_eq!(
                db.admit(&user, &job).await?,
                Admission::Replay(job.execution().clone())
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn north_storage_process_witness() -> Check {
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
            let job = receipts::proposal("started", "fp", "execution-started")?;
            let session = job.session().ok_or("missing session")?;
            let _session = db
                .create(
                    &user,
                    &RequestKey::new("create")?,
                    &Fingerprint::new("init")?,
                    session,
                )
                .await?;
            for (active, reserved) in [
                (request("started")?, request("reserved")?),
                (
                    job,
                    receipts::proposal("reserved", "fp", "execution-reserved")?,
                ),
            ] {
                for proposal in [&active, &reserved] {
                    assert_eq!(
                        db.admit(&user, proposal).await?,
                        Admission::Fresh(proposal.execution().clone())
                    );
                }
                let _committed = db
                    .change(
                        &user,
                        active.execution(),
                        Snapshot::admitted().revision(),
                        Change::Start,
                    )
                    .await?;
            }
            std::fs::File::create_new(directory.join("crash"))?;
            // Deliberately bypass Drop on both connection and process lease.
            std::process::exit(0);
        }
        _ => return Err("unknown test stage".into()),
    }
    Ok(())
}

#[tokio::test]
async fn incompatible_schema_fails_closed() -> Check {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("state");
    drop(SqliteStore::open(&path)?);
    Connection::open(&path)?.execute_batch("DROP TABLE observations;")?;
    assert!(matches!(SqliteStore::open(&path), Err(Error::Incompatible)));
    Ok(())
}

#[tokio::test]
async fn failure_of_observation_rolls_back_dispatch() -> Check {
    let temp = tempfile::tempdir()?;
    let db = SqliteStore::open(&temp.path().join("state"))?;
    let user = owner()?;
    let job = request("job")?;
    let _receipt = db.admit(&user, &job).await?;
    db.database
        .connection
        .lock()
        .map_err(|_| "poisoned")?
        .execute_batch(
            "CREATE TEMP TRIGGER fail BEFORE INSERT ON observations
         BEGIN SELECT RAISE(ABORT,'forced failure'); END;",
        )?;
    let first = Snapshot::admitted();
    assert!(matches!(
        db.change(&user, job.execution(), first.revision(), Change::Start)
            .await,
        Err(StoreError::Backend(_))
    ));
    assert_eq!(db.snapshot(&user, job.execution()).await?, first);
    Ok(())
}

#[path = "../../../../tests/storage_contract/mod.rs"]
mod contract;

#[tokio::test]
async fn public_contract() -> Check {
    let temp = tempfile::tempdir()?;
    let db = SqliteStore::open(&temp.path().join("state"))?;
    contract::assert_store_contract(&db).await
}

#[tokio::test]
async fn competing_start_claims_have_one_winner() -> Check {
    let temp = tempfile::tempdir()?;
    let db = SqliteStore::open(&temp.path().join("state"))?;
    let user = owner()?;
    let job = request("race")?;
    let _receipt = db.admit(&user, &job).await?;
    let barrier = tokio::sync::Barrier::new(2);
    let id = job.execution();
    let start = || async {
        barrier.wait().await;
        db.change(&user, id, Snapshot::admitted().revision(), Change::Start)
            .await
    };
    let (first, second) = tokio::join!(start(), start());
    assert!(matches!(
        (first, second),
        (Ok(_), Err(StoreError::Conflict)) | (Err(StoreError::Conflict), Ok(_))
    ));
    assert_eq!(
        db.snapshot(&user, job.execution()).await?.cursor(),
        Cursor::new(1)
    );
    Ok(())
}

#[tokio::test]
async fn storage_ceiling_applies_on_every_open() -> Check {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("state");
    for _ in 0..2 {
        let db = SqliteStore::open(&path)?;
        let connection = db.database.connection.lock().map_err(|_| "poisoned")?;
        let page: u32 = connection.query_row("PRAGMA page_size", [], |r| r.get(0))?;
        let count: u32 = connection.query_row("PRAGMA max_page_count", [], |r| r.get(0))?;
        assert_eq!(page.checked_mul(count), Some(268_435_456));
        let durability: i32 = connection.query_row("PRAGMA synchronous", [], |r| r.get(0))?;
        assert_eq!(durability, 3);
    }
    Ok(())
}

#[tokio::test]
async fn damaged_tail_is_not_settled_or_exposed_to_another_scope() -> Check {
    let temp = tempfile::tempdir()?;
    let db = SqliteStore::open(&temp.path().join("state"))?;
    let user = owner()?;
    let neighbor = Owner::new(user.principal().clone(), ScopeId::new("other")?);
    let job = request("same")?;
    for scope in [&user, &neighbor] {
        let _receipt = db.admit(scope, &job).await?;
        let _active = db
            .change(
                scope,
                job.execution(),
                Snapshot::admitted().revision(),
                Change::Start,
            )
            .await?;
    }
    db.database
        .connection
        .lock()
        .map_err(|_| "poisoned")?
        .execute(
            "DELETE FROM observations WHERE principal=? AND scope=?",
            params![user.principal().as_str(), user.scope().as_str()],
        )?;
    assert!(matches!(
        recover(&db, &user, NonZeroUsize::MIN).await,
        Err(StoreError::Corrupt)
    ));
    recover(&db, &neighbor, NonZeroUsize::MIN).await?;
    assert_eq!(
        db.snapshot(&neighbor, job.execution()).await?.state(),
        State::Terminal(Outcome::Indeterminate)
    );
    Ok(())
}

#[tokio::test]
async fn receipt_does_not_reserve_the_database_writer() -> Check {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("state");
    let db = SqliteStore::open(&path)?;
    let user = owner()?;
    let job = request("existing")?;
    let _receipt = db.admit(&user, &job).await?;
    // A competing write reservation permits read snapshots but not BEGIN IMMEDIATE.
    let mut other = Connection::open(&path)?;
    let _writer = other.transaction_with_behavior(TransactionBehavior::Immediate)?;
    assert_eq!(
        db.receipt(&user, &job).await?,
        Some(job.execution().clone())
    );
    assert_eq!(db.receipt(&user, &request("unseen")?).await?, None);
    Ok(())
}
