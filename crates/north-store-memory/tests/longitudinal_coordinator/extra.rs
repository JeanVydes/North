//! Retention-guard, concurrency-pinning, and unsupported-store coordinator tests.

use std::{
    convert::Infallible,
    num::{NonZeroU32, NonZeroU64, NonZeroUsize},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use north_runtime::{
    Admission, AdmissionGeneration, Change, Cursor, ExecutionId, Fingerprint, Observation, Outcome,
    Owner, RequestKey, ResultContract, ResultLifetime, RetainedStatus, RetentionPolicy, Revision,
    SessionId, Snapshot, Store, Stored, Submission,
    supervisor::{GenerationPolicy, SupervisionError, Supervisor, admit_behavior},
};
use north_store_memory::Memory;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::{TestResult, fast_policy, owner, start_sup, sub, wait_terminal};

#[tokio::test]
async fn live_retained_blocks_premature_retirement_then_retires_after_ttl() -> TestResult {
    let owner = owner()?;
    let bytes = NonZeroUsize::new(64).ok_or("bytes")?;
    let store = Memory::with_result_limits(bytes, bytes)?;
    let (sup, stop, worker) = start_sup(store, &owner, 4, fast_policy(1, 4)).await?;
    let contract = ResultContract::new("num", NonZeroU32::MIN)?;
    let ttl = NonZeroU64::new(80).ok_or("ttl")?;
    let policy = RetentionPolicy::new(
        contract.clone(),
        ResultLifetime::Elapsed(ttl),
        NonZeroUsize::MIN,
    );
    let r0 = sub(None, "ret-0")?.retaining(policy.clone(), |v: u8, out| {
        *out.first_mut().ok_or(())? = v;
        Ok::<_, ()>(1)
    })?;
    let (Admission::Fresh(id0), _) =
        admit_behavior(&sup, &owner, r0, |_, _, _| Ok::<_, ()>(async { 9_u8 })).await?
    else {
        return Err("expected fresh retained".into());
    };
    assert_eq!(wait_terminal(&sup, &owner, &id0).await?, Outcome::Completed);

    let (Admission::Fresh(id1), _) =
        admit_behavior(&sup, &owner, sub(None, "plain-1")?, |_, _, _| {
            Ok::<_, ()>(async {})
        })
        .await?
    else {
        return Err("expected fresh plain".into());
    };
    assert_eq!(wait_terminal(&sup, &owner, &id1).await?, Outcome::Completed);
    sup.reclaim_eligible(&owner).await?;
    let replay_req = sub(None, "ret-0")?.retaining(policy, |_: u8, _| Ok::<_, ()>(1))?;
    let (Admission::Replay(replayed), _) = admit_behavior(&sup, &owner, replay_req, |_, _, _| {
        Ok::<_, ()>(async { 0_u8 })
    })
    .await?
    else {
        return Err("expected replay while retained result is live".into());
    };
    assert_eq!(replayed, id0);

    let reader = sup.retained_result_reader(
        &owner,
        None,
        id0.clone(),
        contract,
        CancellationToken::new(),
    )?;
    assert!(matches!(reader.read().await?, RetainedStatus::Ready(d) if d == [9]));
    tokio::time::sleep(Duration::from_millis(120)).await;
    sup.reclaim_eligible(&owner).await?;
    let stale = sub(None, "explicit-stale")?.with_generation(AdmissionGeneration::INITIAL);
    let err = admit_behavior(&sup, &owner, stale, |_, _, _| Ok::<_, ()>(async {})).await;
    assert!(matches!(err, Err(SupervisionError::Retired)));
    stop.cancel();
    worker.await??;
    Ok(())
}

#[tokio::test]
async fn concurrent_work_stays_pinned_and_explicit_stale_is_retired() -> TestResult {
    let owner = owner()?;
    let (sup, stop, worker) = start_sup(Memory::new(), &owner, 4, fast_policy(1, 4)).await?;
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let runs = Arc::new(AtomicUsize::new(0));
    let (entered_c, release_c, runs_c) = (entered.clone(), release.clone(), runs.clone());
    let (Admission::Fresh(id0), done0) =
        admit_behavior(&sup, &owner, sub(None, "slow-0")?, move |_, _, _| {
            Ok::<_, ()>(async move {
                runs_c.fetch_add(1, Ordering::SeqCst);
                entered_c.notify_one();
                release_c.notified().await;
            })
        })
        .await?
    else {
        return Err("expected fresh".into());
    };
    entered.notified().await;
    let (Admission::Fresh(id1), _) =
        admit_behavior(&sup, &owner, sub(None, "fast-1")?, |_, _, _| {
            Ok::<_, ()>(async {})
        })
        .await?
    else {
        return Err("expected fresh".into());
    };
    assert_eq!(wait_terminal(&sup, &owner, &id1).await?, Outcome::Completed);
    sup.reclaim_eligible(&owner).await?;
    assert!(matches!(
        sup.observations()
            .next(&owner, &id0, Cursor::new(0))
            .await?,
        Some((_, Observation::Started))
    ));
    release.notify_one();
    done0.ok_or("missing completion channel")?.await?;
    assert_eq!(runs.load(Ordering::SeqCst), 1);

    let (Admission::Fresh(id2), _) =
        admit_behavior(&sup, &owner, sub(None, "fast-2")?, |_, _, _| {
            Ok::<_, ()>(async {})
        })
        .await?
    else {
        return Err("expected fresh".into());
    };
    assert_eq!(wait_terminal(&sup, &owner, &id2).await?, Outcome::Completed);
    sup.reclaim_eligible(&owner).await?;
    let stale = sub(None, "stale-0")?.with_generation(AdmissionGeneration::INITIAL);
    let err = admit_behavior(&sup, &owner, stale, |_, _, _| Ok::<_, ()>(async {})).await;
    assert!(matches!(err, Err(SupervisionError::Retired)));
    stop.cancel();
    worker.await??;
    Ok(())
}

#[tokio::test]
async fn unsupported_store_rejects_explicit_generation_policy() -> TestResult {
    struct NoGen(Memory);
    macro_rules! fwd {
        ($($f:ident($($a:ident: $t:ty),*) -> $r:ty);* $(;)?) => {
            $(async fn $f(&self, $($a: $t),*) -> Stored<$r, Infallible> { self.0.$f($($a),*).await })*
        }
    }
    impl Store for NoGen {
        type Error = Infallible;
        fwd! {
            create(o: &Owner, k: &RequestKey, f: &Fingerprint, s: &SessionId) -> SessionId;
            exists(o: &Owner, s: &SessionId) -> bool;
            close(o: &Owner, s: &SessionId) -> ();
            belongs_to_session(o: &Owner, e: &ExecutionId, s: &SessionId) -> bool;
            receipt(o: &Owner, s: &Submission) -> Option<ExecutionId>;
            admit(o: &Owner, s: &Submission) -> Admission;
            snapshot(o: &Owner, e: &ExecutionId) -> Snapshot;
            change(o: &Owner, e: &ExecutionId, r: Revision, c: Change<'_>) -> Snapshot;
            request_cancel(o: &Owner, e: &ExecutionId) -> Snapshot;
            next(o: &Owner, e: &ExecutionId, c: Cursor) -> Option<(Cursor, Observation)>;
            pending(o: &Owner, b: NonZeroUsize) -> Vec<(ExecutionId, Snapshot)>;
        }
    }
    let owner = owner()?;
    let res = Supervisor::start_with_policy(
        NoGen(Memory::new()),
        &owner,
        NonZeroUsize::MIN,
        NonZeroUsize::MIN,
        Some(GenerationPolicy::default()),
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(res, Err(SupervisionError::Unsupported)));
    Ok(())
}

struct SharedStore(Arc<Memory>);
macro_rules! fwd {
    ($($f:ident($($a:ident: $t:ty),*) -> $r:ty);* $(;)?) => {
        $(async fn $f(&self, $($a: $t),*) -> Stored<$r, Infallible> { self.0.$f($($a),*).await })*
    }
}
impl Store for SharedStore {
    type Error = Infallible;
    fn supports_generations(&self) -> bool {
        true
    }
    fwd! {
        create(o: &Owner, k: &RequestKey, f: &Fingerprint, s: &SessionId) -> SessionId;
        create_in_generation(o: &Owner, k: &RequestKey, f: &Fingerprint, s: &SessionId, g: AdmissionGeneration) -> SessionId;
        exists(o: &Owner, s: &SessionId) -> bool;
        close(o: &Owner, s: &SessionId) -> ();
        belongs_to_session(o: &Owner, e: &ExecutionId, s: &SessionId) -> bool;
        receipt(o: &Owner, s: &Submission) -> Option<ExecutionId>;
        admit(o: &Owner, s: &Submission) -> Admission;
        snapshot(o: &Owner, e: &ExecutionId) -> Snapshot;
        change(o: &Owner, e: &ExecutionId, r: Revision, c: Change<'_>) -> Snapshot;
        request_cancel(o: &Owner, e: &ExecutionId) -> Snapshot;
        next(o: &Owner, e: &ExecutionId, c: Cursor) -> Option<(Cursor, Observation)>;
        pending(o: &Owner, b: NonZeroUsize) -> Vec<(ExecutionId, Snapshot)>;
        retire_closed_sessions(o: &Owner, f: AdmissionGeneration) -> usize;
        retire_session_generation(o: &Owner, s: &SessionId, f: AdmissionGeneration) -> usize;
        retire_sessionless_generation(o: &Owner, f: AdmissionGeneration) -> usize;
        generation_watermarks(o: &Owner) -> Option<north_runtime::GenerationWatermarks>;
    }
}

#[tokio::test]
async fn late_and_duplicate_session_closes_do_not_advance_later_generation() -> TestResult {
    let owner = owner()?;
    let store = Arc::new(Memory::new());
    let probe = Arc::clone(&store);
    let cap = NonZeroUsize::new(4).ok_or("cap")?;
    let stop = CancellationToken::new();
    let (sup, worker) = Supervisor::start_with_policy(
        SharedStore(store),
        &owner,
        cap,
        cap,
        Some(fast_policy(4, 2)),
        stop.clone(),
    )
    .await?;
    let create = |k: &'static str, s: &'static str| {
        let sup = &sup;
        let owner = &owner;
        async move {
            let sid = SessionId::new(s)?;
            let created = sup
                .create(
                    owner,
                    &RequestKey::new(k)?,
                    &Fingerprint::new("fp")?,
                    &sid,
                    None,
                )
                .await?;
            Ok::<_, Box<dyn std::error::Error>>(created)
        }
    };
    let gen_of = |sid: SessionId| {
        let probe = Arc::clone(&probe);
        let owner = owner.clone();
        async move {
            let wm = probe
                .generation_watermarks(&owner)
                .await?
                .ok_or("missing watermarks")?;
            let g = wm
                .sessions
                .iter()
                .find(|s| s.id == sid)
                .ok_or("missing session")?
                .creation_generation
                .get();
            Ok::<_, Box<dyn std::error::Error>>((
                g,
                wm.closed_in_highest_session_generation,
                wm.closed_floor.get(),
            ))
        }
    };
    let sid_a = create("ka", "sess-a").await?;
    let sid_b = create("kb", "sess-b").await?;
    let sid_c = create("kc", "sess-c").await?;
    sup.close(&owner, &sid_a).await?;
    // Duplicate close of a still-present closed session must not count twice (1/2, not 2/2).
    sup.close(&owner, &sid_a).await?;
    let sid_check = create("k0", "sess-0").await?;
    assert_eq!(gen_of(sid_check.clone()).await?.0, 0);

    // Second distinct close in gen 0 rotates to gen 1; late gen-0 closes must not count in gen 1.
    sup.close(&owner, &sid_b).await?;
    sup.close(&owner, &sid_c).await?;
    sup.close(&owner, &sid_check).await?;

    let sid_d = create("kd", "sess-d").await?;
    let (gen_d, closed_in_1, _) = gen_of(sid_d.clone()).await?;
    assert_eq!((gen_d, closed_in_1), (1, 0));
    sup.close(&owner, &sid_d).await?;
    let sid_e = create("ke", "sess-e").await?;
    let (gen_e, _, floor) = gen_of(sid_e).await?;
    assert_eq!(gen_e, 1);
    assert!(floor >= 1);
    stop.cancel();
    worker.await??;
    Ok(())
}
