//! Bounded source-only validation. A readable terminal history is not proof
//! that its payloads fit the destination, nor that a fingerprint is authentic.
use super::*;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
enum Rejection {
    #[error("source exceeds the fixture budget")]
    Limit,
    #[error("source contains unfinished work")]
    Pending,
    #[error("source history does not match its committed snapshot")]
    History,
}

fn row_owner(row: &rusqlite::Row<'_>) -> Checked<Owner> {
    Ok(Owner::new(
        PrincipalId::new(row.get::<_, String>("principal")?)?,
        ScopeId::new(row.get::<_, String>("scope")?)?,
    ))
}

fn sessions(db: &Connection) -> Checked<()> {
    let mut stmt =
        db.prepare("SELECT principal,scope,session,request,fingerprint FROM sessions")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        row_owner(row)?;
        SessionId::new(row.get::<_, String>("session")?)?;
        RequestKey::new(row.get::<_, String>("request")?)?;
        Fingerprint::new(row.get::<_, String>("fingerprint")?)?;
    }
    Ok(())
}

fn inventory(db: &Connection) -> Checked<()> {
    // The source opener bounds file and row bytes. Bound total validation
    // work separately before allocating any typed record from these tables.
    let over: bool = db.query_row(
        "SELECT (SELECT count(*) FROM sessions)>64 OR
                (SELECT count(*) FROM executions)>128 OR
                (SELECT count(*) FROM observations)>1024",
        [],
        |row| row.get(0),
    )?;
    if over {
        return Err(Rejection::Limit.into());
    }
    sessions(db)?;
    let mut stmt =
        db.prepare("SELECT principal,scope,session,request,fingerprint,execution FROM executions")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let who = row_owner(row)?;
        let job = Submission::new(
            row.get::<_, Option<String>>("session")?
                .map(SessionId::new)
                .transpose()?,
            RequestKey::new(row.get::<_, String>("request")?)?,
            Fingerprint::new(row.get::<_, String>("fingerprint")?)?,
            ExecutionId::new(row.get::<_, String>("execution")?)?,
        );
        // Closed sessions retain receipts but lookup must deny their use.
        if let Some(session) = job.session()
            && !exists(db, &who, session)?
        {
            if !matches!(lookup(db, &who, &job), Err(StoreError::Missing)) {
                return Err(Rejection::History.into());
            }
        } else if lookup(db, &who, &job)?.as_ref() != Some(job.execution()) {
            return Err(Rejection::History.into());
        }
        history(db, &who, job.execution())?;
    }
    Ok(())
}

fn history(db: &Connection, who: &Owner, id: &ExecutionId) -> Checked<()> {
    let stored = records::load(db, who, id)?;
    if !matches!(stored.state(), State::Terminal(_)) {
        return Err(Rejection::Pending.into());
    }
    let total: i64 = db.query_row(
        "SELECT count(*) FROM observations WHERE principal=? AND scope=? AND execution=?",
        params![who.principal().as_str(), who.scope().as_str(), id.as_str()],
        |r| r.get(0),
    )?;
    if u64::try_from(total)? != stored.cursor().get() {
        return Err(Rejection::History.into());
    }
    let mut at = Snapshot::admitted();
    while let Some((cursor, event)) = records::next(db, who, id, at.cursor())? {
        let change = match event {
            Observation::Started => Change::Start,
            Observation::Inference(event) => Change::Observe(event),
            Observation::Terminal(Outcome::Cancelled) if at.state() == State::Admitted => {
                Change::Cancel
            }
            Observation::Terminal(outcome) => {
                // Running cancellation leaves no observation. Check that a
                // legal ordering exists, not when that cancellation happened.
                if stored.revision().get() != stored.cursor().get() {
                    at = at.advance(Change::Cancel)?.0;
                }
                Change::Settle(outcome)
            }
        };
        at = at.advance(change)?.0;
        if at.cursor() != cursor {
            return Err(Rejection::History.into());
        }
    }
    if at != stored {
        return Err(Rejection::History.into());
    }
    Ok(())
}

fn check(dir: &TempDir) -> Checked<()> {
    let source = dir.path().join("source.db");
    let before = fs::read(&source)?;
    let result = with_source(dir, inventory);
    assert_eq!(before, fs::read(&source)?);
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    result
}

async fn populate(dir: &TempDir) -> Checked<()> {
    let db = SqliteStore::open(&dir.path().join("source.db"))?;
    for (principal, scope) in [("alice", "a"), ("alice", "b"), ("bob", "a")] {
        let who = Owner::new(PrincipalId::new(principal)?, ScopeId::new(scope)?);
        write(&db, &who, native::initial_usage()?).await?;
        let job = submission()?;
        db.close(&who, job.session().ok_or("missing session")?)
            .await?;
        let extra = SessionId::new("extra")?;
        db.create(
            &who,
            &RequestKey::new("second")?,
            &Fingerprint::new("init")?,
            &extra,
        )
        .await?;
        for (key, session) in [("unscoped", None), ("scoped", Some(extra))] {
            let job = Submission::new(
                session,
                RequestKey::new("submit")?,
                Fingerprint::new("digest")?,
                ExecutionId::new(key)?,
            );
            let id = job.execution();
            assert_eq!(db.admit(&who, &job).await?, Admission::Fresh(id.clone()));
            if job.session().is_some() {
                db.change(&who, id, Revision::new(0), Change::Cancel)
                    .await?;
            } else {
                let start = db.change(&who, id, Revision::new(0), Change::Start).await?;
                let stopping = db
                    .change(&who, id, start.revision(), Change::Cancel)
                    .await?;
                db.change(
                    &who,
                    id,
                    stopping.revision(),
                    Change::Settle(Outcome::Indeterminate),
                )
                .await?;
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn every_partition_and_receipt_scope_is_checked() -> Checked<()> {
    let dir = sandbox()?;
    populate(&dir).await?;
    check(&dir)?;
    for mutation in [
        "UPDATE sessions SET request='bad key' WHERE principal='bob' AND session='extra'",
        "UPDATE executions SET fingerprint='' WHERE scope='b' AND session IS NULL",
        "UPDATE executions SET usage=x'7b7d' WHERE principal='bob' AND execution='execution'",
        "UPDATE observations SET position=9 WHERE scope='b' AND position=2",
        "INSERT INTO observations VALUES('bob','a','scoped',2,'failed',NULL)",
        "UPDATE observations SET kind='started',body=NULL WHERE principal='bob' AND position=2 AND execution='execution'",
    ] {
        let copy = sandbox()?;
        let path = copy.path().join("source.db");
        fs::copy(dir.path().join("source.db"), &path)?;
        check(&copy)?;
        Connection::open(&path)?.execute_batch(mutation)?;
        assert!(check(&copy).is_err(), "{mutation}");
    }
    Ok(())
}

#[tokio::test]
async fn unfinished_work_is_rejected_without_recovery() -> Checked<()> {
    let dir = sandbox()?;
    populate(&dir).await?;
    let path = dir.path().join("source.db");
    let who = Owner::new(PrincipalId::new("other")?, ScopeId::new("b")?);
    let job = Submission::new(
        None,
        RequestKey::new("submit")?,
        Fingerprint::new("digest")?,
        ExecutionId::new("pending")?,
    );
    let id = job.execution();
    assert_eq!(
        SqliteStore::open(&path)?.admit(&who, &job).await?,
        Admission::Fresh(id.clone())
    );
    let pending = || {
        let error = check(&dir).err().ok_or("unfinished work accepted")?;
        assert_eq!(error.downcast_ref::<Rejection>(), Some(&Rejection::Pending));
        Ok::<_, Box<dyn StdError + Send + Sync>>(())
    };
    pending()?;
    let active = SqliteStore::open(&path)?
        .change(&who, id, Revision::new(0), Change::Start)
        .await?;
    pending()?;
    SqliteStore::open(&path)?
        .change(&who, id, active.revision(), Change::Cancel)
        .await?;
    pending()
}

#[test]
fn refuse_oversized_inventory() -> Checked<()> {
    let dir = sandbox()?;
    let path = dir.path().join("source.db");
    drop(SqliteStore::open(&path)?);
    let db = Connection::open(&path)?;
    db.execute_batch(
        "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<64)
         INSERT INTO sessions SELECT 'alice','a','s'||i,'r'||i,'fp',0 FROM n",
    )?;
    drop(db);
    check(&dir)?;
    Connection::open(&path)?
        .execute_batch("INSERT INTO sessions VALUES('alice','a','extra','extra','fp',0)")?;
    let error = check(&dir).err().ok_or("oversized inventory accepted")?;
    assert_eq!(error.downcast_ref::<Rejection>(), Some(&Rejection::Limit));
    Ok(())
}
