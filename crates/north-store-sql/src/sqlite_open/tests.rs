//! Real Linux lease and opening witnesses; neither path touches existing data.

mod receipts;

use std::{
    error::Error,
    os::unix::fs::{PermissionsExt, symlink},
};

use north_runtime::{Fingerprint, Owner, PrincipalId, RequestKey, ScopeId, SessionId, Store};

use super::{OpenError, provision, run};

type Test = Result<(), Box<dyn Error>>;

#[tokio::test]
async fn secure_profile_refuses_legacy_and_runs_sealed_fresh_store() -> Test {
    let home = std::env::var_os("HOME").ok_or("test needs a private local home")?;
    let sandbox = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(home)?;
    let fresh = sandbox.path().join("fresh.db");
    match provision(fresh.clone()).await {
        Err(OpenError::Limits) => {
            assert!(!fresh.exists(), "failed attestation touched filesystem");
            assert!(
                std::env::var_os("NORTH_TEST_SQLITE_ATTESTED").is_none(),
                "explicit security profile must attest; check native build flags"
            );
            return Ok(());
        }
        result => result?,
    }

    let before = std::fs::read(&fresh)?;
    assert!(matches!(
        provision(fresh.clone()).await,
        Err(OpenError::Path)
    ));
    assert_eq!(before, std::fs::read(&fresh)?);

    let legacy = sandbox.path().join("unsealed.db");
    std::fs::copy(&fresh, &legacy)?;
    assert!(matches!(
        run(legacy.clone(), |_| async {}).await,
        Err(OpenError::Path)
    ));
    assert_eq!(before, std::fs::read(&legacy)?);

    reject_prior_seal(
        &legacy, &before,
        b"north-sql/sqlite-v3/sha256:d1d2824676c4cab0a1aa3a85053078cb08fa87be07d3e9f58b97a0a93b066d15",
    ).await?;
    let prior = sandbox.path().join("prior-v4.db");
    std::fs::copy(&fresh, &prior)?;
    reject_prior_seal(
        &prior, &before,
        b"north-sql/sqlite-v4/sha256:618feef8917edfe27bd78d190e49853b79bd07b35505c1313ebd5fbfb18e7b37",
    ).await?;

    let journal = sandbox.path().join("fresh.db-journal");
    symlink(&legacy, &journal)?;
    assert!(matches!(
        run(fresh.clone(), |_| async {}).await,
        Err(OpenError::Path)
    ));
    assert_eq!(before, std::fs::read(&fresh)?);
    assert!(journal.is_symlink());
    std::fs::remove_file(&journal)?;

    truncated_sidecar_is_rejected(&fresh, &journal, &before).await?;

    let owner = Owner::new(PrincipalId::new("alice")?, ScopeId::new("scope")?);
    let key = RequestKey::new("create")?;
    let seal = Fingerprint::new("test")?;
    let session = SessionId::new("session")?;
    let expected = session.clone();
    let result = run(fresh.clone(), move |store| async move {
        store.create(&owner, &key, &seal, &session).await
    })
    .await??;
    assert_eq!(result, expected);
    abandoned_waiter_keeps_lease(fresh).await
}

async fn reject_prior_seal(path: &std::path::Path, before: &[u8], old: &[u8]) -> Test {
    // The old authenticated format must be rejected even if the database
    // header and schema would pass the new reader; the check is nonmutating.
    let name = "user.north_sql_format";
    let file = std::fs::File::open(path)?;
    rustix::fs::fsetxattr(&file, name, old, rustix::fs::XattrFlags::CREATE)?;
    assert!(matches!(
        run(path.to_owned(), |_| async {}).await,
        Err(OpenError::Path)
    ));
    assert_eq!(std::fs::read(path)?, before);
    let mut actual = [0; 128];
    let bytes = rustix::fs::fgetxattr(&file, name, &mut actual)?;
    assert_eq!(actual.get(..bytes), Some(old));
    Ok(())
}

async fn truncated_sidecar_is_rejected(
    fresh: &std::path::Path,
    journal: &std::path::Path,
    before: &[u8],
) -> Test {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    let mut truncated = [0; 512];
    truncated
        .get_mut(..8)
        .ok_or("invalid fixture buffer")?
        .copy_from_slice(&[0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7]);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(journal)?
        .write_all(&truncated)?;
    assert!(matches!(
        run(fresh.to_owned(), |_| async {}).await,
        Err(OpenError::Format)
    ));
    assert_eq!(truncated.as_slice(), std::fs::read(journal)?);
    assert_eq!(before, std::fs::read(fresh)?);
    std::fs::remove_file(journal)?;
    Ok(())
}

async fn abandoned_waiter_keeps_lease(path: std::path::PathBuf) -> Test {
    let (ready, started) = tokio::sync::oneshot::channel();
    let (stop, shutdown) = tokio::sync::oneshot::channel();
    let waiter = run(path.clone(), move |_store| async move {
        let _ = ready.send(());
        let _ = shutdown.await;
    });
    started.await?;
    drop(waiter);
    assert!(matches!(
        run(path.clone(), |_| async {}).await,
        Err(OpenError::Held)
    ));
    stop.send(())
        .map_err(|()| "service abandoned stop receiver")?;
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            match run(path.clone(), |_| async {}).await {
                Err(OpenError::Held) => tokio::task::yield_now().await,
                outcome => return outcome,
            }
        }
    })
    .await??;
    Ok(())
}

#[tokio::test]
async fn secure_profile_hot_journal_recovers_committed_bytes() -> Test {
    use sea_orm::ConnectionTrait;
    use std::{
        path::PathBuf,
        process::Command,
        time::{Duration, Instant},
    };

    let home = std::env::var_os("HOME").ok_or("test needs a private local home")?;
    let sandbox = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(home)?;
    let path = sandbox.path().join("hot.db");
    if let Err(error) = provision(path.clone()).await {
        if matches!(error, OpenError::Limits)
            && std::env::var_os("NORTH_TEST_SQLITE_ATTESTED").is_none()
        {
            assert!(!path.exists());
            return Ok(());
        }
        return Err(error.into());
    }
    let (db, held) = super::bootstrap::open(path.clone()).await?;
    db.execute_unprepared(
        "WITH RECURSIVE rows(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM rows WHERE i<300)
         INSERT INTO sessions SELECT zeroblob(256),zeroblob(256),CAST(printf('s%04d',i) AS BLOB),
         CAST(printf('r%04d',i) AS BLOB),zeroblob(256),0 FROM rows",
    )
    .await?;
    super::close(db).await?;
    drop(held);

    let before = std::fs::read(&path)?;
    let ready = sandbox.path().join("spill-ready");
    let mut worker = Command::new(std::env::current_exe()?)
        .args(["--exact", "sqlite_open::tests::secure_profile_crash_child"])
        .env("NORTH_SQL_TEST_CHILD", &path)
        .env("NORTH_SQL_TEST_READY", &ready)
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready.exists() && worker.try_wait()?.is_none() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let _ = worker.kill();
    assert!(
        !worker.wait()?.success(),
        "child did not hold an uncommitted transaction"
    );
    assert!(ready.exists(), "child did not confirm SQLite cache spill");
    assert_ne!(before, std::fs::read(&path)?);
    let mut journal = path.as_os_str().to_owned();
    journal.push("-journal");
    let journal = PathBuf::from(journal);
    let hot = std::fs::read(&journal)?;
    assert_eq!(
        hot.get(..8),
        Some([0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7].as_slice())
    );
    run(path.clone(), |_| async {}).await?;
    assert_eq!(before, std::fs::read(&path)?);
    assert!(
        !journal.exists(),
        "SQLite did not clean up the accepted journal"
    );
    Ok(())
}

#[tokio::test]
async fn secure_profile_crash_child() -> Test {
    use sea_orm::{ConnectionTrait, TransactionTrait};
    let Some(path) = std::env::var_os("NORTH_SQL_TEST_CHILD") else {
        return Ok(());
    };
    let ready = std::env::var_os("NORTH_SQL_TEST_READY").ok_or("missing child test barrier")?;
    let (db, held) = super::bootstrap::open(path.into()).await?;
    db.execute_unprepared("PRAGMA cache_size=4; PRAGMA cache_spill=ON")
        .await?;
    let tx = db.begin().await?;
    tx.execute_unprepared("UPDATE sessions SET closed=1")
        .await?;
    std::fs::write(ready, "spill barrier")?;
    std::future::pending::<()>().await;
    tx.rollback().await?;
    super::close(db).await?;
    drop(held);
    Ok(())
}
