//! Bounded memory and longitudinal soak tests for `Memory` and `PersistentMemory`.

use std::{
    error::Error,
    num::NonZeroUsize,
    path::Path,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use north_runtime::{
    Admission, Cursor, ExecutionId, Fingerprint, Observation, Outcome, Owner, PrincipalId,
    RequestKey, ScopeId, SessionId, Store, Submission,
    supervisor::{GenerationPolicy, Supervisor, admit_behavior},
};
use north_store_memory::{Memory, PersistentMemory};
use tokio_util::sync::CancellationToken;

type TestResult = Result<(), Box<dyn Error>>;

fn nz(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap_or(NonZeroUsize::MIN)
}

fn owner() -> Result<Owner, Box<dyn Error>> {
    Ok(Owner::new(PrincipalId::new("soak")?, ScopeId::new("b5")?))
}

fn policy() -> GenerationPolicy {
    GenerationPolicy {
        max_admissions_per_session_generation: nz(4),
        max_sessionless_admissions_per_generation: nz(4),
        max_closed_sessions_per_generation: nz(4),
        max_retained_bytes_per_generation: None,
        max_generation_age: None,
    }
}

fn sub(session: Option<&SessionId>, label: &str) -> Result<Submission, Box<dyn Error>> {
    Ok(Submission::new(
        session.cloned(),
        RequestKey::new(label)?,
        Fingerprint::new("soak-fp")?,
        ExecutionId::new(label)?,
    ))
}

async fn wait_done<S: Store + Send + Sync + 'static>(
    sup: &Supervisor<S>,
    owner: &Owner,
    id: &ExecutionId,
) -> TestResult {
    let mut cursor = Cursor::new(0);
    loop {
        match sup.observations().next(owner, id, cursor).await? {
            Some((_, Observation::Terminal(Outcome::Completed))) => return Ok(()),
            Some((next, _)) => cursor = next,
            None => tokio::task::yield_now().await,
        }
    }
}

fn vm_rss_kib() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status.lines().find_map(|line| {
        line.strip_prefix("VmRSS:")?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()
    })
}

fn dir_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|e| e.metadata().ok())
        .filter(std::fs::Metadata::is_file)
        .map(|m| m.len())
        .sum()
}

async fn run_cycles<S: Store + Send + Sync + 'static>(
    store: S,
    cycles: usize,
    label: &str,
) -> Result<(u64, u64, u64, f64), Box<dyn Error>> {
    let owner = owner()?;
    let stop = CancellationToken::new();
    let (sup, worker) =
        Supervisor::start_with_policy(store, &owner, nz(8), nz(8), Some(policy()), stop.clone())
            .await?;
    let start_rss = vm_rss_kib().unwrap_or(0);
    let mut mid_rss = start_rss;
    let started = Instant::now();
    for i in 0..cycles {
        let sid = SessionId::new(format!("{label}-s-{i}"))?;
        let created = sup
            .create(
                &owner,
                &RequestKey::new(format!("{label}-sk-{i}"))?,
                &Fingerprint::new("soak-sfp")?,
                &sid,
                None,
            )
            .await?;
        let (Admission::Fresh(id_s), _) = admit_behavior(
            &sup,
            &owner,
            sub(Some(&created), &format!("{label}-e-{i}"))?,
            |_, _, _| Ok::<_, ()>(async {}),
        )
        .await?
        else {
            return Err("expected fresh sessioned".into());
        };
        wait_done(&sup, &owner, &id_s).await?;
        sup.close(&owner, &created).await?;

        let (Admission::Fresh(id_l), _) = admit_behavior(
            &sup,
            &owner,
            sub(None, &format!("{label}-l-{i}"))?,
            |_, _, _| Ok::<_, ()>(async {}),
        )
        .await?
        else {
            return Err("expected fresh sessionless".into());
        };
        wait_done(&sup, &owner, &id_l).await?;
        if i % 8 == 7 {
            sup.reclaim_eligible(&owner).await?;
        }
        if i == cycles / 2 {
            mid_rss = vm_rss_kib().unwrap_or(0);
        }
    }
    sup.reclaim_eligible(&owner).await?;
    let end_rss = vm_rss_kib().unwrap_or(0);
    let elapsed = started.elapsed().as_secs_f64();
    stop.cancel();
    drop(sup);
    worker.await??;
    Ok((start_rss, mid_rss, end_rss, elapsed))
}

#[tokio::test]
async fn soak_longitudinal_reclamation_stays_bounded() -> TestResult {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("b5-soak-ci-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;

    let _ = run_cycles(Memory::new(), 160, "mem").await?;
    let pm = PersistentMemory::open(&dir, None)?;
    let _ = run_cycles(pm, 160, "pm").await?;
    let disk = dir_bytes(&dir);
    let reopened = PersistentMemory::open(&dir, None)?;
    let wm = reopened
        .generation_watermarks(&owner()?)
        .await?
        .ok_or("missing watermarks")?;
    assert!(wm.closed_floor.get() >= 30);
    assert!(wm.sessionless_floor.get() >= 30);
    assert_eq!(wm.sessions, [] as [north_runtime::SessionWatermark; 0]);
    assert!(
        disk < 16 * 1024 * 1024,
        "unexpected WAL/checkpoint growth: {disk}"
    );
    drop(reopened);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[tokio::test]
#[ignore = "prolonged Block 5 soak measurement; run explicitly in release mode"]
async fn soak_prolonged_rss_stability() -> TestResult {
    let cycles: usize = std::env::var("NORTH_SOAK_CYCLES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1000);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("b5-soak-long-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;

    let (m0, mm, m1, mt) = run_cycles(Memory::new(), cycles, "lm").await?;
    println!(
        "SOAK memory cycles={cycles} elapsed_s={mt:.3} rss_kib_start={m0} rss_kib_mid={mm} rss_kib_end={m1} rss_delta_kib={}",
        i64::try_from(m1).unwrap_or(0) - i64::try_from(m0).unwrap_or(0)
    );
    let (p0, pm_mid, p1, pt) =
        run_cycles(PersistentMemory::open(&dir, None)?, cycles, "lp").await?;
    let disk = dir_bytes(&dir);
    println!(
        "SOAK persistent_memory cycles={cycles} elapsed_s={pt:.3} rss_kib_start={p0} rss_kib_mid={pm_mid} rss_kib_end={p1} rss_delta_kib={} disk_bytes={disk}",
        i64::try_from(p1).unwrap_or(0) - i64::try_from(p0).unwrap_or(0)
    );
    assert!(m1 <= m0.saturating_add(64 * 1024));
    assert!(p1 <= p0.saturating_add(64 * 1024));
    assert!(disk < 32 * 1024 * 1024);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
