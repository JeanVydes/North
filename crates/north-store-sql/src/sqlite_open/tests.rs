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
    durable_capacity(fresh.clone()).await?;
    abandoned_waiter_keeps_lease(fresh).await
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

// A failed 33rd create cannot leave a host row. Existing identities remain
// usable after the original sealed pool has closed and the store reopens.
async fn durable_capacity(path: std::path::PathBuf) -> Test {
    use north_runtime::StoreError;
    use raep_ports::DurableSessionJournal;
    type Check = Result<(), Box<dyn std::error::Error + Send + Sync>>;
    let owner = Owner::new(PrincipalId::new("protocol")?, ScopeId::new("capacity")?);
    let original = owner.clone();
    let first: Check = run(path.clone(), move |store| async move {
        let (store, _journal) = store.with_journal(&original);
        let fp = Fingerprint::new("fresh")?;
        for i in 0..32 {
            let id = SessionId::new(format!("id-{i}"))?;
            let key = RequestKey::new(format!("key-{i}"))?;
            assert_eq!(store.create(&original, &key, &fp, &id).await?, id);
        }
        let extra = SessionId::new("overflow")?;
        assert!(matches!(
            store
                .create(&original, &RequestKey::new("overflow")?, &fp, &extra)
                .await,
            Err(StoreError::Limit)
        ));
        Ok(())
    })
    .await?;
    first.map_err(|e| e.to_string())?;
    let reopened: Check = run(path, move |store| async move {
        let (store, journal) = store.with_journal(&owner);
        let extra = SessionId::new("overflow")?;
        assert!(!store.exists(&owner, &extra).await?);
        let id = store
            .create(
                &owner,
                &RequestKey::new("key-0")?,
                &Fingerprint::new("fresh")?,
                &extra,
            )
            .await?;
        assert_eq!(id.as_str(), "id-0");
        let lease = journal.acquire(id.as_str(), "host", 120_000).await?;
        let state = journal
            .recover(id.as_str(), 1, 4096, 1, lease.fencing_token)
            .await?;
        assert_eq!(state.high_water, 0);
        journal.release(&lease).await?;
        Ok(())
    })
    .await?;
    reopened.map_err(|e| e.to_string())?;
    Ok(())
}
