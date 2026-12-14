//! Compare independent native writes and reads, not an import or format upgrade.
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

use norte::{FinishReason, StreamEvent, Usage};
use north_store_sql::sqlite_open::{OpenError, provision, run};

use super::*;

mod preflight;

type Checked<T> = Result<T, Box<dyn StdError + Send + Sync>>;

fn submission() -> Checked<Submission> {
    Ok(Submission::new(
        Some(SessionId::new("session")?),
        RequestKey::new("submit")?,
        Fingerprint::new("digest")?,
        ExecutionId::new("execution")?,
    ))
}

async fn write(db: &(impl Store + Sync), who: &Owner, usage: Usage) -> Checked<Snapshot> {
    let done = write_events(
        db,
        who,
        [
            StreamEvent::Usage(usage.clone()),
            StreamEvent::Finish(FinishReason::Other("vendor-specific finish".into())),
        ],
    )
    .await?;
    assert_eq!(done.usage(), &usage);
    Ok(done)
}

async fn write_events(
    db: &(impl Store + Sync),
    who: &Owner,
    events: [StreamEvent; 2],
) -> Checked<Snapshot> {
    let job = submission()?;
    let session = job.session().ok_or("missing fixture session")?;
    let id = job.execution();
    assert_eq!(
        db.create(
            who,
            &RequestKey::new("open")?,
            &Fingerprint::new("init")?,
            session
        )
        .await?,
        *session
    );
    assert_eq!(db.admit(who, &job).await?, Admission::Fresh(id.clone()));
    let mut at = db.change(who, id, Revision::new(0), Change::Start).await?;
    for event in events {
        at = db
            .change(who, id, at.revision(), Change::Observe(Box::new(event)))
            .await?;
    }
    let done = db
        .change(who, id, at.revision(), Change::Settle(Outcome::Completed))
        .await?;
    assert_eq!(done.state(), State::Terminal(Outcome::Completed));
    Ok(done)
}

async fn read(db: &(impl Store + Sync), who: &Owner, usage: Usage) -> Checked<Snapshot> {
    let job = submission()?;
    let id = job.execution();
    assert!(
        db.exists(who, job.session().ok_or("missing fixture session")?)
            .await?
    );
    assert_eq!(db.receipt(who, &job).await?, Some(id.clone()));
    assert_eq!(db.admit(who, &job).await?, Admission::Replay(id.clone()));
    let finish = StreamEvent::Finish(FinishReason::Other("vendor-specific finish".into()));
    let mut cursor = Cursor::new(0);
    for (position, expected) in [
        (1, Observation::Started),
        (
            2,
            Observation::Inference(Box::new(StreamEvent::Usage(usage))),
        ),
        (3, Observation::Inference(Box::new(finish))),
        (4, Observation::Terminal(Outcome::Completed)),
    ] {
        let next = Cursor::new(position);
        assert_eq!(db.next(who, id, cursor).await?, Some((next, expected)));
        cursor = next;
    }
    assert_eq!(db.next(who, id, cursor).await?, None);
    let done = db.snapshot(who, id).await?;
    assert_eq!(done.cursor(), cursor);
    Ok(done)
}

// Only inspect closed synthetic databases, never a live adapter's connection.
fn payloads(path: &Path, query: &str) -> Checked<Vec<Vec<u8>>> {
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let usage: Vec<u8> = db.query_row(query, [], |row| row.get(0))?;
    let mut records = vec![usage];
    let mut stmt =
        db.prepare("SELECT body FROM observations WHERE kind='inference' ORDER BY position")?;
    for body in stmt.query_map([], |row| row.get::<_, Vec<u8>>(0))? {
        records.push(body?);
    }
    assert_eq!(records.len(), 3);
    Ok(records)
}

async fn provision_fixture(fresh: &Path) -> Checked<bool> {
    match provision(fresh.to_path_buf()).await {
        Err(OpenError::Limits)
            if std::env::var_os("NORTH_TEST_SQLITE_ATTESTED").is_none()
                && std::env::var_os("CI").is_none() =>
        {
            assert!(!fresh.exists());
            return Ok(false);
        }
        result => result?,
    }
    Ok(true)
}

#[tokio::test]
async fn native_payloads_survive_independent_reopen() -> Checked<()> {
    let sandbox = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(std::env::var_os("HOME").ok_or("private home required")?)?;
    let legacy = sandbox.path().join("legacy.db");
    let fresh = sandbox.path().join("fresh.db");
    if !provision_fixture(&fresh).await? {
        return Ok(());
    }
    let who = Owner::new(PrincipalId::new("alice")?, ScopeId::new("local")?);
    let usage = native::initial_usage()?;
    let expected = write(&SqliteStore::open(&legacy)?, &who, usage.clone()).await?;
    assert_eq!(
        read(&SqliteStore::open(&legacy)?, &who, usage.clone()).await?,
        expected
    );
    let original = fs::read(&legacy)?;
    assert!(matches!(
        run(legacy.clone(), |_| async {}).await,
        Err(OpenError::Path)
    ));
    assert_eq!(fs::read(&legacy)?, original);

    let writer = who.clone();
    let report = usage.clone();
    let written = run(fresh.clone(), move |db| async move {
        write(&db, &writer, report).await
    })
    .await??;
    assert_eq!(written, expected);
    let reopened = run(fresh.clone(), move |db| async move {
        read(&db, &who, usage).await
    })
    .await??;
    assert_eq!(reopened, expected);
    assert_eq!(
        payloads(&legacy, "SELECT usage FROM executions")?,
        payloads(
            &fresh,
            "SELECT usage_payload FROM executions WHERE receipt_scope = session"
        )?
    );
    Ok(())
}
