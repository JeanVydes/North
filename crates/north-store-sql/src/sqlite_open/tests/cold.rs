use super::{OpenError, Test, provision, run};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::Command,
    time::{Duration, Instant},
};

#[tokio::test]
async fn presync_crash_accepts_only_matching_untouched_pages() -> Test {
    let home = std::env::var_os("HOME").ok_or("test requires a private local home")?;
    let sandbox = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(home)?;
    let path = sandbox.path().join("cold.db");
    if let Err(error) = provision(path.clone()).await {
        if matches!(error, OpenError::Limits)
            && std::env::var_os("NORTH_TEST_SQLITE_ATTESTED").is_none()
        {
            assert!(!path.exists());
            return Ok(());
        }
        return Err(error.into());
    }
    let before = fs::read(&path)?;
    let ready = sandbox.path().join("write-ready");
    let mut writer = Command::new(std::env::current_exe()?)
        .args(["--exact", "sqlite_open::tests::secure_profile_crash_child"])
        .env("NORTH_SQL_TEST_CHILD", &path)
        .env("NORTH_SQL_TEST_READY", &ready)
        .env("NORTH_SQL_TEST_COLD", "1")
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready.exists() && writer.try_wait()?.is_none() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    writer.kill()?;
    assert!(!writer.wait()?.success());
    assert!(ready.exists(), "missed the pre-sync transaction barrier");
    assert_eq!(fs::read(&path)?, before);
    let journal = sandbox.path().join("cold.db-journal");
    let untouched = fs::read(&journal)?;
    assert_eq!(untouched.get(..12), Some([0; 12].as_slice()));

    let mut damaged = untouched.clone();
    let end_of_preimage = damaged.len().checked_sub(5).ok_or("truncated fixture")?;
    *damaged.get_mut(end_of_preimage).ok_or("missing preimage")? ^= 0xff;
    fs::write(&journal, &damaged)?;
    assert!(matches!(
        run(path.clone(), |_| async {}).await,
        Err(OpenError::Format)
    ));
    assert_eq!(fs::read(&journal)?, damaged);
    assert_eq!(fs::read(&path)?, before);

    fs::write(&journal, &untouched)?;
    run(path.clone(), |_| async {}).await?;
    assert_eq!(fs::read(&path)?, before);
    assert_eq!(
        fs::read(&journal)?,
        untouched,
        "North rewrote the cold sidecar"
    );
    run(path.clone(), |store| async move {
        store.verify_journal_mode(true).await
    })
    .await??;
    assert!(
        !journal.exists(),
        "SQLite did not replace and unlink its own journal"
    );
    run(path, |_| async {}).await?;
    Ok(())
}
