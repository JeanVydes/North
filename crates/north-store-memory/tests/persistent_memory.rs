//! Restart recovery, locking, corruption fail-closed, TTL, and compaction tests for [`PersistentMemory`].

use std::{
    error::Error,
    num::{NonZeroU32, NonZeroU64, NonZeroUsize},
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use north_runtime::{
    Admission, AdmissionGeneration, Change, Cursor, ExecutionId, Fingerprint, Observation, Outcome,
    Owner, PrincipalId, RequestKey, ResultContract, ResultLifetime, RetainedStatus,
    RetentionPolicy, ScopeId, SessionId, Store, StoreError, Submission,
    supervisor::{GenerationPolicy, SupervisionError, Supervisor, admit_behavior},
};
use north_store_memory::{Durability, PersistenceError, PersistentMemory, ResultLimits};
use tokio_util::sync::CancellationToken;

type TestResult = Result<(), Box<dyn Error>>;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Result<Self, Box<dyn Error>> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "persist-mem-{label}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn owner() -> Result<Owner, Box<dyn Error>> {
    Ok(Owner::new(PrincipalId::new("pm-p")?, ScopeId::new("pm-s")?))
}

fn sub(session: Option<&SessionId>, name: &str) -> Result<Submission, Box<dyn Error>> {
    Ok(Submission::new(
        session.cloned(),
        RequestKey::new(name)?,
        Fingerprint::new("fp")?,
        ExecutionId::new(name)?,
    ))
}

fn limits() -> Result<ResultLimits, Box<dyn Error>> {
    let bytes = NonZeroUsize::new(1024).ok_or("bytes")?;
    let slots = NonZeroUsize::new(16).ok_or("slots")?;
    Ok(ResultLimits::new(bytes, bytes, slots, slots)?)
}

#[tokio::test]
async fn reopen_preserves_sessions_floors_observations_and_reconciles_pending() -> TestResult {
    let dir = TempDir::new("reopen")?;
    let owner = owner()?;
    let sid = SessionId::new("s-persist")?;
    let pending_id = ExecutionId::new("in-flight")?;
    let done_id = ExecutionId::new("done-0")?;
    {
        let store = PersistentMemory::open(&dir.0, Some(limits()?))?;
        assert_eq!(store.durability(), Durability::Persistent);
        store
            .create_in_generation(
                &owner,
                &RequestKey::new("sk")?,
                &Fingerprint::new("fp")?,
                &sid,
                AdmissionGeneration::new(3),
            )
            .await?;
        let d_req = sub(Some(&sid), done_id.as_str())?.with_generation(AdmissionGeneration::new(3));
        assert!(matches!(
            store.admit(&owner, &d_req).await?,
            Admission::Fresh(_)
        ));
        let s0 = store.snapshot(&owner, &done_id).await?;
        let s1 = store
            .change(&owner, &done_id, s0.revision(), Change::Start)
            .await?;
        store
            .change(
                &owner,
                &done_id,
                s1.revision(),
                Change::Settle(Outcome::Completed),
            )
            .await?;
        store
            .retire_session_generation(&owner, &sid, AdmissionGeneration::new(4))
            .await?;
        let p_req =
            sub(Some(&sid), pending_id.as_str())?.with_generation(AdmissionGeneration::new(4));
        assert!(matches!(
            store.admit(&owner, &p_req).await?,
            Admission::Fresh(_)
        ));
        let p0 = store.snapshot(&owner, &pending_id).await?;
        store
            .change(&owner, &pending_id, p0.revision(), Change::Start)
            .await?;
    }

    let reopened = PersistentMemory::open(&dir.0, Some(limits()?))?;
    assert!(reopened.exists(&owner, &sid).await?);
    let stale = sub(Some(&sid), "stale-3")?.with_generation(AdmissionGeneration::new(3));
    assert!(matches!(
        reopened.admit(&owner, &stale).await,
        Err(StoreError::Retired)
    ));
    let cap = NonZeroUsize::new(4).ok_or("cap")?;
    let stop = CancellationToken::new();
    let policy = GenerationPolicy {
        max_admissions_per_session_generation: NonZeroUsize::MIN,
        max_sessionless_admissions_per_generation: NonZeroUsize::MIN,
        max_closed_sessions_per_generation: NonZeroUsize::MIN,
        max_retained_bytes_per_generation: None,
        max_generation_age: None,
    };
    let (sup, worker) =
        Supervisor::start_with_policy(reopened, &owner, cap, cap, Some(policy), stop.clone())
            .await?;
    let obs = sup.observations();
    assert!(matches!(
        obs.next(&owner, &pending_id, Cursor::new(0)).await?,
        Some((_, Observation::Started))
    ));
    assert!(matches!(
        obs.next(&owner, &pending_id, Cursor::new(1)).await?,
        Some((_, Observation::Terminal(Outcome::Indeterminate)))
    ));
    let (Admission::Fresh(after_id), _) =
        admit_behavior(&sup, &owner, sub(Some(&sid), "after-reopen")?, |_, _, _| {
            Ok::<_, ()>(async {})
        })
        .await?
    else {
        return Err("expected fresh after reopen".into());
    };
    wait_done(&sup, &owner, &after_id).await?;
    let err = admit_behavior(&sup, &owner, stale, |_, _, _| Ok::<_, ()>(async {})).await;
    assert!(matches!(err, Err(SupervisionError::Retired)));
    stop.cancel();
    worker.await??;
    Ok(())
}

async fn wait_done(
    sup: &Supervisor<PersistentMemory>,
    owner: &Owner,
    id: &ExecutionId,
) -> TestResult {
    let mut c = Cursor::new(0);
    loop {
        match sup.observations().next(owner, id, c).await? {
            Some((_, Observation::Terminal(Outcome::Completed))) => return Ok(()),
            Some((at, _)) => c = at,
            None => tokio::task::yield_now().await,
        }
    }
}

#[tokio::test]
async fn retained_result_survives_restart_within_ttl_and_expires_after() -> TestResult {
    let dir = TempDir::new("ttl")?;
    let owner = owner()?;
    let contract = ResultContract::new("val", NonZeroU32::MIN)?;
    let long_id = ExecutionId::new("long-ttl")?;
    let short_id = ExecutionId::new("short-ttl")?;
    {
        let store = PersistentMemory::open(&dir.0, Some(limits()?))?;
        let cap = NonZeroUsize::new(2).ok_or("cap")?;
        let stop = CancellationToken::new();
        let (sup, worker) = Supervisor::start(store, &owner, cap, cap, stop.clone()).await?;
        let long_p = RetentionPolicy::new(
            contract.clone(),
            ResultLifetime::Elapsed(NonZeroU64::new(10_000).ok_or("ttl")?),
            NonZeroUsize::MIN,
        );
        let short_p = RetentionPolicy::new(
            contract.clone(),
            ResultLifetime::Elapsed(NonZeroU64::new(40).ok_or("ttl")?),
            NonZeroUsize::MIN,
        );
        let r_long = sub(None, long_id.as_str())?.retaining(long_p, |v: u8, out| {
            *out.first_mut().ok_or(())? = v;
            Ok::<_, ()>(1)
        })?;
        let r_short = sub(None, short_id.as_str())?.retaining(short_p, |v: u8, out| {
            *out.first_mut().ok_or(())? = v;
            Ok::<_, ()>(1)
        })?;
        let _ =
            admit_behavior(&sup, &owner, r_long, |_, _, _| Ok::<_, ()>(async { 41_u8 })).await?;
        let _ =
            admit_behavior(&sup, &owner, r_short, |_, _, _| Ok::<_, ()>(async { 7_u8 })).await?;
        for target in [&long_id, &short_id] {
            wait_done(&sup, &owner, target).await?;
        }
        stop.cancel();
        worker.await??;
    }
    tokio::time::sleep(Duration::from_millis(80)).await;
    let reopened = PersistentMemory::open(&dir.0, Some(limits()?))?;
    let cap = NonZeroUsize::new(2).ok_or("cap")?;
    let stop = CancellationToken::new();
    let (sup, worker) = Supervisor::start(reopened, &owner, cap, cap, stop.clone()).await?;
    let long_reader = sup.retained_result_reader(
        &owner,
        None,
        long_id,
        contract.clone(),
        CancellationToken::new(),
    )?;
    let short_reader =
        sup.retained_result_reader(&owner, None, short_id, contract, CancellationToken::new())?;
    assert!(matches!(long_reader.read().await?, RetainedStatus::Ready(b) if b == [41]));
    assert!(matches!(
        short_reader.read().await?,
        RetainedStatus::Expired
    ));
    stop.cancel();
    worker.await??;
    Ok(())
}

#[test]
fn exclusive_lock_and_fail_closed_corruption() -> TestResult {
    let dir = TempDir::new("lock-corrupt")?;
    let first = PersistentMemory::open(&dir.0, None)?;
    assert!(matches!(
        PersistentMemory::open(&dir.0, None),
        Err(PersistenceError::Locked)
    ));
    drop(first);

    let wal = dir.0.join("wal.log");
    std::fs::write(&wal, "{\"bad\":true}\n")?;
    let before = std::fs::read(&wal)?;
    assert!(matches!(
        PersistentMemory::open(&dir.0, None),
        Err(PersistenceError::Corrupt)
    ));
    assert_eq!(std::fs::read(&wal)?, before);

    std::fs::remove_file(&wal)?;
    let ckpt = dir.0.join("checkpoint.json");
    std::fs::write(&ckpt, "{\"format_version\":99}\n")?;
    let c_before = std::fs::read(&ckpt)?;
    assert!(matches!(
        PersistentMemory::open(&dir.0, None),
        Err(PersistenceError::Corrupt)
    ));
    assert_eq!(std::fs::read(&ckpt)?, c_before);
    Ok(())
}

#[tokio::test]
async fn compaction_after_64_mutations_reopens_cleanly() -> TestResult {
    let dir = TempDir::new("compact")?;
    let owner = owner()?;
    {
        let store = PersistentMemory::open(&dir.0, None)?;
        for i in 0..40_usize {
            let sid = SessionId::new(format!("cs-{i}"))?;
            store
                .create(
                    &owner,
                    &RequestKey::new(format!("ck-{i}"))?,
                    &Fingerprint::new("fp")?,
                    &sid,
                )
                .await?;
            store.close(&owner, &sid).await?;
        }
    }
    assert!(dir.0.join("checkpoint.json").is_file());
    let reopened = PersistentMemory::open(&dir.0, None)?;
    let sid = SessionId::new("after-compact")?;
    reopened
        .create(
            &owner,
            &RequestKey::new("after-k")?,
            &Fingerprint::new("fp")?,
            &sid,
        )
        .await?;
    assert!(reopened.exists(&owner, &sid).await?);
    Ok(())
}
