//! Native inference and schema compatibility witnesses.
use super::*;
use norte::{FinishReason, StreamEvent, Usage};

async fn observe(
    db: &SqliteStore,
    who: &Owner,
    id: &ExecutionId,
    at: &Snapshot,
    event: &StreamEvent,
) -> ResultOf<Snapshot> {
    db.change(
        who,
        id,
        at.revision(),
        Change::Observe(Box::new(event.clone())),
    )
    .await
}

pub(super) fn initial_usage() -> serde_json::Result<Usage> {
    let mut usage: Usage =
        serde_json::from_str(r#"{"vendor":{"future":{"buckets":[0,{"opaque":"retained"}]}}}"#)?;
    usage.input_tokens = Some(u64::MAX);
    usage.reasoning_tokens = Some(19);
    Ok(usage)
}

#[tokio::test]
async fn native_usage_and_finish_survive_reopen() -> Check {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("state");
    let who = owner()?;
    let job = request("native")?;
    let id = job.execution();
    let db = SqliteStore::open(&path)?;
    assert_eq!(db.admit(&who, &job).await?, Admission::Fresh(id.clone()));
    let active = db.change(&who, id, Revision::new(0), Change::Start).await?;
    let mut usage = initial_usage()?;
    let first = observe(&db, &who, id, &active, &StreamEvent::Usage(usage.clone())).await?;
    assert_eq!(first.usage(), &usage);
    usage.input_tokens = None;
    usage.output_tokens = Some(0);
    usage.reasoning_tokens = Some(3);
    usage.cache_read_tokens = Some(11);
    usage.cache_write_tokens = Some(0);
    let report = StreamEvent::Usage(usage.clone());
    let latest = observe(&db, &who, id, &first, &report).await?;
    let finish = StreamEvent::Finish(FinishReason::Other("vendor-specific finish".into()));
    let observed = observe(&db, &who, id, &latest, &finish).await?;
    assert_eq!(observed.state(), State::Active);
    let completed = db
        .change(
            &who,
            id,
            observed.revision(),
            Change::Settle(Outcome::Completed),
        )
        .await?;
    drop(db);

    let db = SqliteStore::open(&path)?;
    assert_eq!(db.snapshot(&who, id).await?.usage(), &usage);
    assert_eq!(db.admit(&who, &job).await?, Admission::Replay(id.clone()));
    for (from, to, event) in [
        (
            first,
            latest.clone(),
            Observation::Inference(Box::new(report)),
        ),
        (
            latest,
            observed.clone(),
            Observation::Inference(Box::new(finish)),
        ),
        (
            observed,
            completed,
            Observation::Terminal(Outcome::Completed),
        ),
    ] {
        assert_eq!(
            db.next(&who, id, from.cursor()).await?,
            Some((to.cursor(), event))
        );
    }
    Ok(())
}

#[tokio::test]
async fn v1_is_rejected_without_rewriting_data() -> Check {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("state");
    drop(SqliteStore::open(&path)?);
    {
        let db = Connection::open(&path)?;
        db.execute_batch(
            "PRAGMA user_version=1;
             CREATE TABLE old_data(value TEXT);
             INSERT INTO old_data VALUES ('preserve');",
        )?;
    }
    let before = std::fs::read(&path)?;
    assert!(matches!(SqliteStore::open(&path), Err(Error::Incompatible)));
    assert_eq!(before, std::fs::read(&path)?);
    Ok(())
}

#[tokio::test]
async fn oversized_native_event_leaves_the_prior_revision_intact() -> Check {
    let temp = tempfile::tempdir()?;
    let db = SqliteStore::open(&temp.path().join("state"))?;
    let user = owner()?;
    let job = request("bounded")?;
    let id = job.execution();
    assert_eq!(db.admit(&user, &job).await?, Admission::Fresh(id.clone()));
    let active = db
        .change(&user, id, Revision::new(0), Change::Start)
        .await?;
    // The payload fits in 48 KiB before JSON escaping; the record does not.
    let event = StreamEvent::TextDelta {
        index: 0,
        text: "\u{0000}".repeat(48 * 1024),
    };
    assert!(matches!(
        observe(&db, &user, id, &active, &event).await,
        Err(StoreError::Limit)
    ));
    assert_eq!(db.snapshot(&user, id).await?, active);
    assert_eq!(db.next(&user, id, active.cursor()).await?, None);
    Ok(())
}

#[tokio::test]
async fn reader_contention_does_not_publish_an_uncommitted_observation() -> Check {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("state");
    let db = SqliteStore::open(&path)?;
    let user = owner()?;
    let job = request("contended")?;
    let id = job.execution();
    assert_eq!(db.admit(&user, &job).await?, Admission::Fresh(id.clone()));
    let active = db
        .change(&user, id, Revision::new(0), Change::Start)
        .await?;

    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let mut auditor = Connection::open_with_flags(&path, flags)?;
    let reader = auditor.transaction()?;
    let records: u32 = reader.query_row("SELECT count(*) FROM executions", [], |row| row.get(0))?;
    assert_eq!(records, 1);
    // Hold a read lock through the entire attempted write, including commit.
    let event = StreamEvent::Usage(initial_usage()?);
    let failed = observe(&db, &user, id, &active, &event).await;
    assert!(matches!(failed, Err(StoreError::Backend(Error::Sql(error)))
        if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)));
    let milliseconds: i64 = db
        .database
        .connection
        .lock()
        .map_err(|_| Error::Poisoned)?
        .pragma_query_value(None, "busy_timeout", |row| row.get(0))?;
    assert_eq!(milliseconds, 250);
    drop(reader);
    assert_eq!(db.snapshot(&user, id).await?, active);
    assert_eq!(db.next(&user, id, active.cursor()).await?, None);
    let committed = observe(&db, &user, id, &active, &event).await?;
    assert_eq!(
        db.next(&user, id, active.cursor()).await?,
        Some((committed.cursor(), Observation::Inference(Box::new(event))))
    );
    Ok(())
}
