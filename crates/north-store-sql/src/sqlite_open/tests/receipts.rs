//! Cross-process recovery of scoped and sessionless North receipts.
//! No RAEP journal is installed and the fixture does not execute a provider.
use super::{OpenError, provision, run};
use north_runtime::{
    Admission, Change, ExecutionId, Fingerprint, Outcome, Owner, PrincipalId, RequestKey, ScopeId,
    SessionId, Snapshot, State, Store, StoreError, Submission, recover,
};
use std::{
    num::NonZeroUsize,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

type Check<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[tokio::test]
async fn process_lease_and_crash_recovery() -> Check {
    let sandbox = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(std::env::var_os("HOME").ok_or("private home required")?)?;
    let path = sandbox.path().join("receipts.db");
    match provision(path.clone()).await {
        Err(OpenError::Limits)
            if std::env::var_os("NORTH_TEST_SQLITE_ATTESTED").is_none()
                && std::env::var_os("CI").is_none() =>
        {
            assert!(!path.exists());
            return Ok(());
        }
        result => result?,
    }
    terminate_after_commit(&path).await?;
    run(path, |db| async move { verify(&db).await }).await?
}

async fn terminate_after_commit(path: &Path) -> Check {
    let ready = path.with_extension("ready");
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", "sqlite_open::tests::receipts::writer"])
        .env("NORTH_SQL_RECEIPT_CHILD", path)
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready.exists() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let contention =
        tokio::time::timeout(Duration::from_secs(5), run(path.to_owned(), |_| async {})).await;
    // Kill the actual writer while it owns the lease; never rely on graceful shutdown.
    child.kill()?;
    assert_eq!(
        std::os::unix::process::ExitStatusExt::signal(&child.wait()?),
        Some(9)
    );
    assert!(ready.exists(), "child failed to commit the four receipts");
    assert!(matches!(contention, Ok(Err(OpenError::Held))));
    Ok(())
}

#[tokio::test]
async fn writer() -> Check {
    let Some(path) = std::env::var_os("NORTH_SQL_RECEIPT_CHILD") else {
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    let ready = path.with_extension("ready");
    run(path, move |db| async move {
        seed(&db).await?;
        std::fs::File::create_new(ready)?;
        tokio::time::sleep(Duration::from_secs(30)).await;
        Err("writer was not terminated".into())
    })
    .await?
}

async fn seed(db: &impl Store) -> Check {
    let user = owner()?;
    let job = proposal("started", "fp", "execution-started")?;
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
        (job, proposal("reserved", "fp", "execution-reserved")?),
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

    Ok(())
}

async fn verify(db: &impl Store) -> Check {
    let user = owner()?;
    assert!(matches!(
        db.pending(&user, NonZeroUsize::MIN).await,
        Err(StoreError::Limit)
    ));
    check(db, &user).await?;
    recover(db, &user, NonZeroUsize::new(4).ok_or("invalid limit")?).await?;
    for (key, expected) in [
        ("started", Outcome::Indeterminate),
        ("reserved", Outcome::Cancelled),
    ] {
        for job in [
            request(key)?,
            proposal(key, "fp", &format!("execution-{key}"))?,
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

fn proposal(key: &str, fingerprint: &str, candidate: &str) -> Check<Submission> {
    Ok(Submission::new(
        Some(SessionId::new("session")?),
        RequestKey::new(key)?,
        Fingerprint::new(fingerprint)?,
        ExecutionId::new(candidate)?,
    ))
}

async fn check(db: &impl Store, who: &Owner) -> Check {
    let bound = NonZeroUsize::new(4).ok_or("invalid limit")?;
    let before = db.pending(who, bound).await?;
    assert_eq!(before.len(), 4);
    for key in ["started", "reserved"] {
        // The same key and digest also exist outside the session.
        let unscoped = request(key)?;
        assert_eq!(
            db.receipt(who, &unscoped).await?,
            Some(unscoped.execution().clone())
        );
        let original = ExecutionId::new(format!("execution-{key}"))?;
        let retry = proposal(key, "fp", "replacement")?;
        assert_eq!(db.receipt(who, &retry).await?, Some(original));
        let changed = proposal(key, "changed", "replacement")?;
        assert!(matches!(
            db.receipt(who, &changed).await,
            Err(StoreError::Conflict)
        ));
        for outsider in [
            Owner::new(PrincipalId::new("other")?, who.scope().clone()),
            Owner::new(who.principal().clone(), ScopeId::new("other")?),
        ] {
            assert!(matches!(
                db.receipt(&outsider, &retry).await,
                Err(StoreError::Missing)
            ));
        }
    }
    let missing = proposal("unseen", "fp", "replacement")?;
    assert_eq!(db.receipt(who, &missing).await?, None);
    assert!(matches!(
        db.snapshot(who, missing.execution()).await,
        Err(StoreError::Missing)
    ));
    let after = db.pending(who, bound).await?;
    assert_eq!(after.len(), before.len());
    assert!(before.iter().all(|entry| after.contains(entry)));
    Ok(())
}
