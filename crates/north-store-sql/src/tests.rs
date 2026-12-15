//! Test native transactions against a disposable SQLite file.

use north_runtime::{
    Admission, Change, Cursor, ExecutionId, Fingerprint, Observation, Owner, PrincipalId,
    RequestKey, Revision, ScopeId, SessionId, Snapshot, State, StoreError, Submission,
};
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection};
use std::{num::NonZeroUsize, time::Duration};

use crate::{admission, observe, records, session};

mod depth;
type Test = Result<(), Box<dyn std::error::Error>>;

pub(super) async fn database(
    corrupt_fixture: bool,
) -> Result<(tempfile::TempDir, sea_orm::DatabaseConnection), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("test.sqlite");
    let mut options = ConnectOptions::new(format!("sqlite://{}?mode=rwc", path.display()));
    options
        .max_connections(2)
        .sqlx_logging(false)
        .map_sqlx_sqlite_opts(move |options| {
            let options = options
                .foreign_keys(true)
                .busy_timeout(Duration::from_secs(2));
            if corrupt_fixture {
                options.pragma("ignore_check_constraints", "ON")
            } else {
                options
            }
        });
    let db = Database::connect(options).await?;
    let version = db
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Sqlite,
            "SELECT sqlite_version() AS version",
        ))
        .await?
        .ok_or("SQLite returned no version")?;
    let version: String = version.try_get("", "version")?;
    eprintln!("SQLite engine {version}");
    db.execute_unprepared(include_str!("schema/sqlite.sql"))
        .await?;
    Ok((directory, db))
}

#[tokio::test]
async fn actual_file_replays_exactly_and_preserves_close_exclusion() -> Test {
    let (_directory, db) = database(false).await?;
    let alice = Owner::new(PrincipalId::new("alice")?, ScopeId::new("workspace")?);
    let other = Owner::new(PrincipalId::new("Alice")?, ScopeId::new("workspace")?);
    let id = SessionId::new("session-a")?;
    let next = SessionId::new("session-b")?;
    let create = RequestKey::new("create")?;
    let exact = Fingerprint::new("exact-commitment")?;
    let different = Fingerprint::new("other-commitment")?;
    assert_eq!(
        session::create(&db, None, None, &alice, &create, &exact, &id).await?,
        id
    );
    assert_eq!(
        session::create(&db, None, None, &alice, &create, &exact, &next).await?,
        id
    );
    assert!(matches!(
        session::create(&db, None, None, &alice, &create, &different, &next).await,
        Err(StoreError::Conflict)
    ));
    let call = RequestKey::new("run")?;
    let first = ExecutionId::new("execution-a")?;
    let one = Submission::new(Some(id.clone()), call.clone(), exact.clone(), first.clone());
    let two = Submission::new(
        Some(id.clone()),
        call,
        exact,
        ExecutionId::new("execution-b")?,
    );
    assert!(matches!(
        admission::receipt(&db, &other, &one).await,
        Err(StoreError::Missing)
    ));
    assert_eq!(admission::receipt(&db, &alice, &one).await?, None);
    let (left, right) = tokio::join!(
        admission::admit(&db, None, &alice, &one),
        admission::admit(&db, None, &alice, &two)
    );
    match (left?, right?) {
        (Admission::Fresh(fresh), Admission::Replay(replay))
        | (Admission::Replay(replay), Admission::Fresh(fresh)) => assert_eq!(fresh, replay),
        actual => return Err(format!("expected one fresh and one replay, got {actual:?}").into()),
    }
    assert!(matches!(
        session::close(&db, None, None, &alice, &id).await,
        Err(StoreError::Conflict)
    ));
    session::create(
        &db,
        None,
        None,
        &alice,
        &RequestKey::new("create-b")?,
        &different,
        &next,
    )
    .await?;
    session::close(&db, None, None, &alice, &next).await?;
    session::close(&db, None, None, &alice, &next).await?;
    let closed = Submission::new(Some(next), RequestKey::new("closed")?, different, first);
    assert!(matches!(
        admission::admit(&db, None, &alice, &closed).await,
        Err(StoreError::Missing)
    ));
    db.close().await?;
    Ok(())
}

#[tokio::test]
async fn stale_or_failed_cas_cannot_change_snapshot_or_append() -> Test {
    let (_directory, db) = database(true).await?;
    let owner = Owner::new(PrincipalId::new("alice")?, ScopeId::new("test")?);
    let first = Submission::new(
        None,
        RequestKey::new("run")?,
        Fingerprint::new("exact")?,
        ExecutionId::new("execution-a")?,
    );
    let id = first.execution();
    let _ = admission::admit(&db, None, &owner, &first).await?;
    let initial = Revision::new(0);
    let (left, right) = tokio::join!(
        records::change(&db, None, &owner, id, initial, Change::Start),
        records::change(&db, None, &owner, id, initial, Change::Start),
    );
    let winner = match (left, right) {
        (Ok(snapshot), Err(StoreError::Conflict)) | (Err(StoreError::Conflict), Ok(snapshot)) => {
            snapshot
        }
        actual => return Err(format!("expected one CAS winner, got {actual:?}").into()),
    };
    assert_eq!(winner.state(), State::Active);
    assert_eq!(winner.revision(), Revision::new(1));
    let position = Cursor::new(1);
    assert_eq!(
        observe::next(&db, &owner, id, Cursor::new(0)).await?,
        Some((position, Observation::Started))
    );
    assert_eq!(observe::next(&db, &owner, id, position).await?, None);
    assert_eq!(
        records::pending(&db, None, &owner, NonZeroUsize::MIN).await?,
        [(id.clone(), winner.clone())]
    );
    let second = Submission::new(
        None,
        RequestKey::new("other-run")?,
        Fingerprint::new("other")?,
        ExecutionId::new("execution-b")?,
    );
    let _ = admission::admit(&db, None, &owner, &second).await?;
    assert!(matches!(
        records::pending(&db, None, &owner, NonZeroUsize::MIN).await,
        Err(StoreError::Limit)
    ));
    let capacity = NonZeroUsize::new(2).ok_or("invalid capacity")?;
    assert_eq!(
        records::pending(&db, None, &owner, capacity).await?.len(),
        2
    );
    let (observed, finished) = append_native_events(&db, &owner, id, &winner).await?;
    reject_corrupt_rows(&db, &owner, &first, observed, &finished).await?;
    db.close().await?;
    Ok(())
}

async fn append_native_events(
    db: &DatabaseConnection,
    owner: &Owner,
    id: &ExecutionId,
    winner: &Snapshot,
) -> Result<(Cursor, Snapshot), Box<dyn std::error::Error>> {
    let position = winner.cursor();
    let mut usage = norte_core::Usage::default();
    usage.input_tokens = Some(u64::MAX);
    usage.cache_write_tokens = Some(0);
    let usage = norte_core::StreamEvent::Usage(usage);
    db.execute_unprepared("CREATE TRIGGER deny_append BEFORE INSERT ON observations BEGIN SELECT RAISE(ABORT, 'test'); END").await?;
    assert!(matches!(
        records::change(
            db,
            None,
            owner,
            id,
            winner.revision(),
            Change::Observe(Box::new(usage.clone()))
        )
        .await,
        Err(StoreError::Backend(_))
    ));
    assert_eq!(records::snapshot(db, owner, id).await?, *winner);
    assert_eq!(observe::next(db, owner, id, position).await?, None);
    db.execute_unprepared("DROP TRIGGER deny_append").await?;
    let observed = records::change(
        db,
        None,
        owner,
        id,
        winner.revision(),
        Change::Observe(Box::new(usage.clone())),
    )
    .await?;
    assert_eq!(
        observe::next(db, owner, id, position).await?,
        Some((observed.cursor(), Observation::Inference(Box::new(usage))))
    );
    let finish =
        norte_core::StreamEvent::Finish(norte_core::FinishReason::Other("vendor-specific".into()));
    let finished = records::change(
        db,
        None,
        owner,
        id,
        observed.revision(),
        Change::Observe(Box::new(finish.clone())),
    )
    .await?;
    assert_eq!(
        observe::next(db, owner, id, observed.cursor()).await?,
        Some((finished.cursor(), Observation::Inference(Box::new(finish))))
    );
    assert_eq!(
        records::snapshot(db, owner, id).await?.usage(),
        observed.usage()
    );
    Ok((observed.cursor(), finished))
}

async fn reject_corrupt_rows(
    db: &DatabaseConnection,
    owner: &Owner,
    first: &Submission,
    observed: Cursor,
    finished: &Snapshot,
) -> Test {
    let id = first.execution();
    db.execute_unprepared(
        "CREATE TABLE body_copy AS SELECT body FROM observations WHERE position=3",
    )
    .await?;
    db.execute_unprepared("UPDATE observations SET body=zeroblob(98305) WHERE position=3")
        .await?;
    assert!(matches!(
        observe::next(db, owner, id, observed).await,
        Err(StoreError::Corrupt)
    ));
    db.execute_unprepared(
        "UPDATE observations SET body=(SELECT body FROM body_copy) WHERE position=3",
    )
    .await?;
    assert_eq!(records::snapshot(db, owner, id).await?, *finished);
    db.execute_unprepared("UPDATE observations SET body=x'FF' WHERE position=3")
        .await?;
    assert!(matches!(
        admission::receipt(db, owner, first).await,
        Err(StoreError::Corrupt)
    ));
    assert!(matches!(
        admission::admit(db, None, owner, first).await,
        Err(StoreError::Corrupt)
    ));
    db.execute_unprepared(
        "UPDATE observations SET body=(SELECT body FROM body_copy) WHERE position=3",
    )
    .await?;
    db.execute_unprepared(
        "UPDATE executions SET usage_payload=zeroblob(98305) WHERE state='active'",
    )
    .await?;
    assert!(matches!(
        records::snapshot(db, owner, id).await,
        Err(StoreError::Corrupt)
    ));
    assert!(matches!(
        admission::receipt(db, owner, first).await,
        Err(StoreError::Corrupt)
    ));
    assert!(matches!(
        admission::admit(db, None, owner, first).await,
        Err(StoreError::Corrupt)
    ));
    let count = db
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM executions",
        ))
        .await?
        .ok_or("missing count")?;
    assert_eq!(count.try_get::<i64>("", "count")?, 2);
    Ok(())
}
