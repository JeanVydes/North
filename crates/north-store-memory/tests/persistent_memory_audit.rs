//! Tests for B4-A-01 (session replay across restarts), B4-A-02 (cumulative
//! policy counter and age hydration), B4-A-03 (lease-before-receipt), and
//! B4-A/B4-C-01 (persisted observation-ack reclamation barrier).

use std::{
    error::Error,
    num::NonZeroUsize,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use north_runtime::{
    Admission, AdmissionGeneration, Cursor, ExecutionId, Fingerprint, Observation, Outcome, Owner,
    PrincipalId, RequestKey, ScopeId, SessionId, Store, Submission,
    supervisor::{GenerationPolicy, SupervisionError, Supervisor, admit_behavior},
};
use north_store_memory::PersistentMemory;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

type TestResult = Result<(), Box<dyn Error>>;
type Started = (
    Supervisor<PersistentMemory>,
    CancellationToken,
    JoinHandle<
        Result<
            (),
            north_runtime::supervisor::SupervisionError<north_store_memory::PersistenceError>,
        >,
    >,
);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Result<Self, Box<dyn Error>> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("pm-audit-{label}-{}-{nanos}", std::process::id()));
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
    Ok(Owner::new(
        PrincipalId::new("aud-p")?,
        ScopeId::new("aud-s")?,
    ))
}

fn sub(session: Option<&SessionId>, name: &str) -> Result<Submission, Box<dyn Error>> {
    Ok(Submission::new(
        session.cloned(),
        RequestKey::new(name)?,
        Fingerprint::new("fp")?,
        ExecutionId::new(name)?,
    ))
}

fn policy(admissions: usize, closed: usize, age: Option<Duration>) -> GenerationPolicy {
    let nz = |n: usize| NonZeroUsize::new(n).unwrap_or(NonZeroUsize::MIN);
    GenerationPolicy {
        max_admissions_per_session_generation: nz(admissions),
        max_sessionless_admissions_per_generation: nz(admissions),
        max_closed_sessions_per_generation: nz(closed),
        max_retained_bytes_per_generation: None,
        max_generation_age: age,
    }
}

async fn start_sup(
    dir: &std::path::Path,
    owner: &Owner,
    pol: GenerationPolicy,
) -> Result<Started, Box<dyn Error>> {
    let store = PersistentMemory::open(dir, None)?;
    let cap = NonZeroUsize::new(4).ok_or("cap")?;
    let stop = CancellationToken::new();
    let (sup, worker) =
        Supervisor::start_with_policy(store, owner, cap, cap, Some(pol), stop.clone()).await?;
    Ok((sup, stop, worker))
}

async fn stop_sup(
    sup: Supervisor<PersistentMemory>,
    stop: CancellationToken,
    worker: JoinHandle<
        Result<
            (),
            north_runtime::supervisor::SupervisionError<north_store_memory::PersistenceError>,
        >,
    >,
) -> TestResult {
    stop.cancel();
    drop(sup);
    worker.await??;
    Ok(())
}

async fn admit_noop(
    sup: &Supervisor<PersistentMemory>,
    owner: &Owner,
    req: Submission,
) -> Result<ExecutionId, Box<dyn Error>> {
    let (Admission::Fresh(id), _) =
        admit_behavior(sup, owner, req, |_, _, _| Ok::<_, ()>(async {})).await?
    else {
        return Err("expected fresh".into());
    };
    Ok(id)
}

async fn create_sess(
    sup: &Supervisor<PersistentMemory>,
    owner: &Owner,
    key: &str,
    fp: &str,
    id: &str,
) -> Result<SessionId, Box<dyn Error>> {
    let sid = SessionId::new(id)?;
    Ok(sup
        .create(
            owner,
            &RequestKey::new(key)?,
            &Fingerprint::new(fp)?,
            &sid,
            None,
        )
        .await?)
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
async fn session_create_replay_survives_restart_after_global_rotation() -> TestResult {
    let dir = TempDir::new("session-replay")?;
    let owner = owner()?;
    let (sup, stop, worker) = start_sup(&dir.0, &owner, policy(8, 1, None)).await?;
    let sid_a = create_sess(&sup, &owner, "key-a", "fp-a", "sess-a").await?;
    let sid_tmp = create_sess(&sup, &owner, "key-tmp", "fp-tmp", "sess-tmp").await?;
    sup.close(&owner, &sid_tmp).await?;
    create_sess(&sup, &owner, "key-b", "fp-b", "sess-b").await?;
    stop_sup(sup, stop, worker).await?;

    let (sup, stop, worker) = start_sup(&dir.0, &owner, policy(8, 1, None)).await?;
    let proposed = SessionId::new("sess-a-dup")?;
    let key_a = RequestKey::new("key-a")?;
    assert_eq!(
        sup.create(&owner, &key_a, &Fingerprint::new("fp-a")?, &proposed, None)
            .await?,
        sid_a
    );
    let conflict = sup
        .create(&owner, &key_a, &Fingerprint::new("wrong")?, &proposed, None)
        .await;
    assert!(matches!(conflict, Err(SupervisionError::Conflict)));
    stop_sup(sup, stop, worker).await
}

#[tokio::test]
async fn policy_counters_and_age_survive_restart() -> TestResult {
    let dir = TempDir::new("counters")?;
    let owner = owner()?;
    let (sup, stop, worker) = start_sup(&dir.0, &owner, policy(2, 4, None)).await?;
    let sid = create_sess(&sup, &owner, "ck", "fp", "cnt-sess").await?;
    let id0 = admit_noop(&sup, &owner, sub(Some(&sid), "c-0")?).await?;
    wait_done(&sup, &owner, &id0).await?;
    stop_sup(sup, stop, worker).await?;

    tokio::time::sleep(Duration::from_millis(25)).await;
    let wm = PersistentMemory::open(&dir.0, None)?
        .generation_watermarks(&owner)
        .await?
        .ok_or("missing watermarks")?;
    let sw = wm
        .sessions
        .iter()
        .find(|s| s.id == sid)
        .ok_or("missing session watermark")?;
    assert_eq!(sw.admissions_in_highest, 1);
    assert!(sw.opened_age_ms >= 15);

    let (sup, stop, worker) = start_sup(&dir.0, &owner, policy(2, 4, None)).await?;
    for name in ["c-1", "c-2"] {
        let id = admit_noop(&sup, &owner, sub(Some(&sid), name)?).await?;
        wait_done(&sup, &owner, &id).await?;
    }
    sup.reclaim_eligible(&owner).await?;
    stop_sup(sup, stop, worker).await?;

    let wm2 = PersistentMemory::open(&dir.0, None)?
        .generation_watermarks(&owner)
        .await?
        .ok_or("missing watermarks")?;
    let sw2 = wm2
        .sessions
        .iter()
        .find(|s| s.id == sid)
        .ok_or("missing session watermark")?;
    assert_eq!(sw2.highest_generation.get(), 1);
    assert_eq!(sw2.generation_floor.get(), 1);

    // Age hydrated across restart triggers rotation immediately under a tight max_generation_age.
    tokio::time::sleep(Duration::from_millis(25)).await;
    let (sup, stop, worker) = start_sup(
        &dir.0,
        &owner,
        policy(8, 4, Some(Duration::from_millis(10))),
    )
    .await?;
    let id3 = admit_noop(&sup, &owner, sub(Some(&sid), "c-3")?).await?;
    wait_done(&sup, &owner, &id3).await?;
    stop_sup(sup, stop, worker).await?;
    let wm3 = PersistentMemory::open(&dir.0, None)?
        .generation_watermarks(&owner)
        .await?
        .ok_or("missing watermarks")?;
    let sw3 = wm3
        .sessions
        .iter()
        .find(|s| s.id == sid)
        .ok_or("missing session watermark")?;
    assert_eq!(sw3.highest_generation.get(), 2);
    Ok(())
}

#[tokio::test]
async fn observation_ack_barrier_persists_across_restart_and_blocks_retirement() -> TestResult {
    let dir = TempDir::new("obs-ack")?;
    let owner = owner()?;
    let id0 = ExecutionId::new("acked-0")?;
    let (sup, stop, worker) = start_sup(&dir.0, &owner, policy(1, 4, None)).await?;
    let got0 = admit_noop(
        &sup,
        &owner,
        sub(None, id0.as_str())?.with_observation_ack(),
    )
    .await?;
    wait_done(&sup, &owner, &got0).await?;
    let got1 = admit_noop(&sup, &owner, sub(None, "other-1")?).await?;
    wait_done(&sup, &owner, &got1).await?;
    sup.reclaim_eligible(&owner).await?;
    assert!(matches!(
        sup.observations()
            .next(&owner, &id0, Cursor::new(1))
            .await?,
        Some((_, Observation::Terminal(Outcome::Completed)))
    ));
    stop_sup(sup, stop, worker).await?;

    let (sup, stop, worker) = start_sup(&dir.0, &owner, policy(1, 4, None)).await?;
    sup.reclaim_eligible(&owner).await?;
    assert!(matches!(
        sup.observations()
            .next(&owner, &id0, Cursor::new(1))
            .await?,
        Some((_, Observation::Terminal(Outcome::Completed)))
    ));
    sup.observations()
        .acknowledge_observations(&owner, &id0)
        .await?;
    let stale = sub(None, "explicit-0")?.with_generation(AdmissionGeneration::INITIAL);
    let err = admit_behavior(&sup, &owner, stale, |_, _, _| Ok::<_, ()>(async {})).await;
    assert!(matches!(err, Err(SupervisionError::Retired)));
    stop_sup(sup, stop, worker).await
}
