//! End-to-end tests for automatic generation rotation and guarded reclamation.

mod extra;

use std::{convert::Infallible, error::Error, num::NonZeroUsize};

use north_runtime::{
    Admission, Cursor, ExecutionId, Fingerprint, Observation, Outcome, Owner, PrincipalId,
    RequestKey, ScopeId, SessionId, Submission,
    supervisor::{GenerationPolicy, SupervisionError, Supervisor, admit_behavior},
};
use north_store_memory::Memory;
use tokio_util::sync::CancellationToken;

type TestResult = Result<(), Box<dyn Error>>;

pub(crate) fn owner() -> Result<Owner, Box<dyn Error>> {
    Ok(Owner::new(
        PrincipalId::new("coord-p")?,
        ScopeId::new("coord-s")?,
    ))
}

pub(crate) fn sub(session: Option<&SessionId>, name: &str) -> Result<Submission, Box<dyn Error>> {
    Ok(Submission::new(
        session.cloned(),
        RequestKey::new(name)?,
        Fingerprint::new("fp")?,
        ExecutionId::new(name)?,
    ))
}

pub(crate) async fn wait_terminal(
    sup: &Supervisor<Memory>,
    owner: &Owner,
    id: &ExecutionId,
) -> Result<Outcome, Box<dyn Error>> {
    let mut cursor = Cursor::new(0);
    loop {
        let Some((at, event)) = sup.observations().next(owner, id, cursor).await? else {
            tokio::task::yield_now().await;
            continue;
        };
        if let Observation::Terminal(outcome) = event {
            return Ok(outcome);
        }
        cursor = at;
    }
}

pub(crate) fn fast_policy(admissions: usize, closed: usize) -> GenerationPolicy {
    let nz = |v: usize| NonZeroUsize::new(v).unwrap_or(NonZeroUsize::MIN);
    GenerationPolicy {
        max_admissions_per_session_generation: nz(admissions),
        max_sessionless_admissions_per_generation: nz(admissions),
        max_closed_sessions_per_generation: nz(closed),
        max_retained_bytes_per_generation: None,
        max_generation_age: None,
    }
}

pub(crate) async fn start_sup(
    store: Memory,
    owner: &Owner,
    cap: usize,
    policy: GenerationPolicy,
) -> Result<
    (
        Supervisor<Memory>,
        CancellationToken,
        tokio::task::JoinHandle<Result<(), SupervisionError<Infallible>>>,
    ),
    Box<dyn Error>,
> {
    let cap = NonZeroUsize::new(cap).ok_or("zero cap")?;
    let stop = CancellationToken::new();
    let (sup, worker) =
        Supervisor::start_with_policy(store, owner, cap, cap, Some(policy), stop.clone()).await?;
    Ok((sup, stop, worker))
}

async fn run_noop(sup: &Supervisor<Memory>, owner: &Owner, req: Submission) -> TestResult {
    let (Admission::Fresh(id), _) =
        admit_behavior(sup, owner, req, |_, _, _| Ok::<_, ()>(async {})).await?
    else {
        return Err("expected fresh admission".into());
    };
    assert_eq!(wait_terminal(sup, owner, &id).await?, Outcome::Completed);
    Ok(())
}

#[tokio::test]
async fn open_session_exceeds_tombstone_limit_via_rotation() -> TestResult {
    let owner = owner()?;
    let (sup, stop, worker) = start_sup(Memory::new(), &owner, 4, fast_policy(16, 8)).await?;
    let sid = SessionId::new("long-open")?;
    sup.create(
        &owner,
        &RequestKey::new("create-long")?,
        &Fingerprint::new("fp")?,
        &sid,
        None,
    )
    .await?;
    for i in 0..1_100_usize {
        run_noop(&sup, &owner, sub(Some(&sid), &format!("op-{i}"))?).await?;
    }
    sup.reclaim_eligible(&owner).await?;
    stop.cancel();
    worker.await??;
    Ok(())
}

#[tokio::test]
async fn sessionless_exceeds_tombstone_limit_via_rotation() -> TestResult {
    let owner = owner()?;
    let (sup, stop, worker) = start_sup(Memory::new(), &owner, 4, fast_policy(16, 8)).await?;
    for i in 0..1_100_usize {
        run_noop(&sup, &owner, sub(None, &format!("sl-{i}"))?).await?;
    }
    sup.reclaim_eligible(&owner).await?;
    stop.cancel();
    worker.await??;
    Ok(())
}

#[tokio::test]
async fn closed_sessions_exceed_session_limit_via_rotation() -> TestResult {
    let owner = owner()?;
    let (sup, stop, worker) = start_sup(Memory::new(), &owner, 4, fast_policy(8, 4)).await?;
    for i in 0..150_usize {
        let sid = SessionId::new(format!("sess-{i}"))?;
        sup.create(
            &owner,
            &RequestKey::new(format!("sk-{i}"))?,
            &Fingerprint::new("fp")?,
            &sid,
            None,
        )
        .await?;
        run_noop(&sup, &owner, sub(Some(&sid), &format!("run-{i}"))?).await?;
        sup.close(&owner, &sid).await?;
    }
    sup.reclaim_eligible(&owner).await?;
    stop.cancel();
    worker.await??;
    Ok(())
}
