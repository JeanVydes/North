//! Dry run for one exact synthetic history. No external paths, database
//! enrollment, provider dispatch, or authority to migrate arbitrary files.
use std::os::unix::fs::{FileExt, MetadataExt};

use rusqlite::{OpenFlags, limits::Limit};
use tempfile::TempDir;

use super::*;

mod inventory;

fn sandbox() -> Checked<TempDir> {
    Ok(tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(std::env::var_os("HOME").ok_or("private home required")?)?)
}

// Trusted, freshly generated fixture directory; no untrusted same-UID writers.
fn with_source<T>(dir: &TempDir, check: impl FnOnce(&Connection) -> Checked<T>) -> Checked<T> {
    let path = dir.path().join("source.db");
    let meta = path.symlink_metadata()?;
    if !meta.is_file()
        || meta.uid() != dir.path().metadata()?.uid()
        || meta.nlink() != 1
        || meta.mode() & 0o077 != 0
        || meta.len() > 1024 * 1024
    {
        return Err("unexpected fixture metadata".into());
    }
    let lease = fs::File::open(&path)?;
    lease.try_lock()?;
    let held = lease.metadata()?;
    let mut versions = [0; 2];
    lease.read_exact_at(&mut versions, 18)?;
    // Read-only SQLite can create sidecars when the header requests WAL.
    if versions != [1, 1] || (held.dev(), held.ino()) != (meta.dev(), meta.ino()) {
        return Err("source requires rollback mode and a stable inode".into());
    }
    for name in ["source.db-wal", "source.db-shm", "source.db-journal"] {
        match dir.path().join(name).symlink_metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            _ => return Err("source sidecar".into()),
        }
    }
    let db = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 131_072)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; BEGIN")?;
    let current = path.symlink_metadata()?;
    if (current.dev(), current.ino()) != (meta.dev(), meta.ino()) {
        return Err("source replaced".into());
    }
    validate_format(&db)?;
    check(&db)
}

fn validate_format(db: &Connection) -> Checked<()> {
    let integrity: String = db.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
    if integrity != "ok" || db.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err("source integrity check failed".into());
    }
    let schema = include_str!("../../schema.sql");
    let scalar = |query: &str| db.query_row(query, [], |row| row.get::<_, i64>(0));
    if scalar("PRAGMA application_id")? != 0x4e52_5448
        || scalar("PRAGMA user_version")? != 2
        || scalar("SELECT count(*) FROM sqlite_schema WHERE sql IS NOT NULL")?
            != i64::try_from(schema.matches(';').count())?
    {
        return Err("not the expected legacy format".into());
    }
    for ddl in schema
        .split_terminator(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        db.query_row("SELECT 1 FROM sqlite_schema WHERE sql=?", [ddl], |_| Ok(()))?;
    }
    Ok(())
}

fn inspect(dir: &TempDir, who: &Owner) -> Checked<[StreamEvent; 2]> {
    with_source(dir, |db| {
        let scalar = |query: &str| db.query_row(query, [], |row| row.get::<_, i64>(0));
        let job = submission()?;
        let session = job.session().ok_or("missing fixture session")?;
        db.query_row(
            "SELECT 1 FROM sessions WHERE principal=? AND scope=? AND session=?
         AND request='open' AND fingerprint='init' AND closed=0",
            params![
                who.principal().as_str(),
                who.scope().as_str(),
                session.as_str()
            ],
            |_| Ok(()),
        )?;
        if scalar("SELECT count(*) FROM sessions")? != 1
            || scalar("SELECT count(*) FROM executions")? != 1
            || scalar("SELECT count(*) FROM observations")? != 4
            || lookup(db, who, &job)?.as_ref() != Some(job.execution())
        {
            return Err("unexpected source inventory or receipt".into());
        }
        events(db, who)
    })
}

fn events(db: &Connection, who: &Owner) -> Checked<[StreamEvent; 2]> {
    let job = submission()?;
    let id = job.execution();
    let mut at = Snapshot::admitted();
    let mut evidence = Vec::new();
    for position in 1..=4 {
        let (cursor, observation) =
            records::next(db, who, id, at.cursor())?.ok_or("short history")?;
        let change = match (position, observation) {
            (1, Observation::Started) => Change::Start,
            (index, Observation::Inference(event))
                if matches!(
                    (index, event.as_ref()),
                    (2, StreamEvent::Usage(_)) | (3, StreamEvent::Finish(_))
                ) =>
            {
                evidence.push(event.as_ref().clone());
                Change::Observe(event)
            }
            (4, Observation::Terminal(Outcome::Completed)) => Change::Settle(Outcome::Completed),
            _ => return Err("unexpected source history".into()),
        };
        at = at.advance(change)?.0;
        if cursor != at.cursor() {
            return Err("source cursor mismatch".into());
        }
    }
    if records::load(db, who, id)? != at {
        return Err("source snapshot disagrees with history".into());
    }
    evidence.try_into().map_err(|_| "missing events".into())
}

#[tokio::test]
async fn settled_history_drives_typed_scratch_reopen() -> Checked<()> {
    let dir = sandbox()?;
    let source = dir.path().join("source.db");
    let scratch = dir.path().join("scratch.db");
    let who = Owner::new(PrincipalId::new("alice")?, ScopeId::new("local")?);
    let usage = native::initial_usage()?;
    let expected = write(&SqliteStore::open(&source)?, &who, usage.clone()).await?;
    let before = fs::read(&source)?;
    let events = inspect(&dir, &who)?;
    assert_eq!(before, fs::read(&source)?);
    if !provision_fixture(&scratch).await? {
        return Ok(());
    }
    let writer = who.clone();
    let written = run(scratch.clone(), move |db| async move {
        write_events(&db, &writer, events).await
    })
    .await??;
    assert_eq!(written, expected);
    let reopened = run(scratch.clone(), move |db| async move {
        read(&db, &who, usage).await
    })
    .await??;
    assert_eq!(reopened, expected);
    assert_eq!(
        payloads(&source, "SELECT usage FROM executions")?,
        payloads(
            &scratch,
            "SELECT usage_payload FROM executions WHERE receipt_scope = session"
        )?
    );
    assert_eq!(before, fs::read(&source)?);
    Ok(())
}

#[tokio::test]
async fn preflight_rejects_busy_dirty_or_inconsistent_source() -> Checked<()> {
    let dir = sandbox()?;
    let source = dir.path().join("source.db");
    let who = Owner::new(PrincipalId::new("alice")?, ScopeId::new("local")?);
    let db = SqliteStore::open(&source)?;
    write(&db, &who, native::initial_usage()?).await?;
    assert!(inspect(&dir, &who).is_err());
    drop(db);
    inspect(&dir, &who)?;
    let sidecar = dir.path().join("source.db-journal");
    std::os::unix::fs::symlink("absent", &sidecar)?;
    assert!(inspect(&dir, &who).is_err());
    assert!(sidecar.is_symlink());
    fs::remove_file(sidecar)?;
    let journal_mode: String =
        Connection::open(&source)?.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    assert_eq!(journal_mode, "wal");
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    assert!(inspect(&dir, &who).is_err());
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[tokio::test]
async fn rejects_damaged_history_without_repair() -> Checked<()> {
    let dir = sandbox()?;
    let source = dir.path().join("source.db");
    let who = Owner::new(PrincipalId::new("alice")?, ScopeId::new("local")?);
    write(&SqliteStore::open(&source)?, &who, native::initial_usage()?).await?;
    inspect(&dir, &who)?;
    for mutation in [
        "UPDATE executions SET usage = x'7b7d'",
        "UPDATE executions SET revision = 5",
        "UPDATE executions SET fingerprint = 'changed'",
        "UPDATE observations SET position=5 WHERE position=2",
        "UPDATE sessions SET closed=1",
        "UPDATE sessions SET fingerprint='altered'",
        "PRAGMA application_id=42",
        "UPDATE executions SET cursor=2",
        "DELETE FROM observations WHERE position = 2",
        "PRAGMA user_version = 3",
        "CREATE TABLE extra(value TEXT)",
    ] {
        let fixture = sandbox()?;
        let damaged = fixture.path().join("source.db");
        fs::copy(&source, &damaged)?;
        inspect(&fixture, &who)?;
        Connection::open(&damaged)?.execute_batch(mutation)?;
        let before = fs::read(&damaged)?;
        assert!(inspect(&fixture, &who).is_err(), "{mutation}");
        assert_eq!(before, fs::read(&damaged)?);
    }
    Ok(())
}

// The source codec can represent a history the new bounded encoder rejects.
// A provisioned scratch file may contain a partial prefix. Never promote it.
#[tokio::test]
async fn incompatible_depth_fails_without_changing_source() -> Checked<()> {
    let dir = sandbox()?;
    let source = dir.path().join("source.db");
    let scratch = dir.path().join("scratch.db");
    let who = Owner::new(PrincipalId::new("alice")?, ScopeId::new("local")?);
    let nested = format!(
        r#"{{"vendor":{{"deep":{}0{}}}}}"#,
        "[".repeat(64),
        "]".repeat(64)
    );
    let usage: Usage = serde_json::from_str(&nested)?;
    write(&SqliteStore::open(&source)?, &who, usage).await?;
    let before = fs::read(&source)?;
    let events = inspect(&dir, &who)?;
    if !provision_fixture(&scratch).await? {
        return Ok(());
    }
    let result = run(scratch, move |db| async move {
        write_events(&db, &who, events).await
    })
    .await?;
    let failure = result.err().ok_or("incompatible source was accepted")?;
    assert!(matches!(
        failure.downcast_ref::<StoreError<north_store_sql::Error>>(),
        Some(StoreError::Limit)
    ));
    assert_eq!(before, fs::read(&source)?);
    Ok(())
}
