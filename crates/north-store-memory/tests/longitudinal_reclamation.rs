//! Regression tests for bounded, monotonic generation-based reclamation in [`Memory`].

use std::{
    num::{NonZeroU32, NonZeroU64, NonZeroUsize},
    time::Duration,
};

use north_runtime::{
    Admission, AdmissionGeneration, Change, Cursor, ExecutionId, Fingerprint, Outcome, Owner,
    PrincipalId, RequestKey, ResultContract, ResultLifetime, RetentionPolicy, Revision, ScopeId,
    SessionId, State, Store, StoreError, Submission,
    supervisor::{SupervisionError, Supervisor, admit_behavior},
};
use north_store_memory::{Memory, ResultLimits};
use tokio_util::sync::CancellationToken;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn owner(name: &str) -> Check<Owner> {
    Ok(Owner::new(PrincipalId::new(name)?, ScopeId::new("scope")?))
}

fn sub(
    session: Option<SessionId>,
    key: &str,
    id: &str,
    generation: AdmissionGeneration,
) -> Check<Submission> {
    Ok(Submission::new(
        session,
        RequestKey::new(key)?,
        Fingerprint::new("exact")?,
        ExecutionId::new(id)?,
    )
    .with_generation(generation))
}

async fn run_to_terminal(store: &Memory, who: &Owner, req: &Submission) -> Check {
    let id = req.execution();
    assert_eq!(store.admit(who, req).await?, Admission::Fresh(id.clone()));
    let active = store
        .change(who, id, Revision::new(0), Change::Start)
        .await?;
    let done = store
        .change(
            who,
            id,
            active.revision(),
            Change::Settle(Outcome::Completed),
        )
        .await?;
    assert_eq!(done.state(), State::Terminal(Outcome::Completed));
    Ok(())
}

#[tokio::test]
async fn open_session_sustains_past_tombstone_capacity_and_rejects_retired_generation() -> Check {
    let store = Memory::new();
    let who = owner("open-sustained")?;
    let sid = SessionId::new("open-session")?;
    store
        .create_in_generation(
            &who,
            &RequestKey::new("open-key")?,
            &Fingerprint::new("sess")?,
            &sid,
            AdmissionGeneration::INITIAL,
        )
        .await?;

    let mut generation = AdmissionGeneration::INITIAL;
    for batch in 0..3_u64 {
        for i in 0..400_u64 {
            let name = format!("os-{batch}-{i}");
            let req = sub(Some(sid.clone()), &name, &name, generation)?;
            run_to_terminal(&store, &who, &req).await?;
        }
        let next = generation.next().ok_or("generation overflow")?;
        let removed = store.retire_session_generation(&who, &sid, next).await?;
        assert!(removed >= 400);
        let stale = sub(
            Some(sid.clone()),
            &format!("os-{batch}-0"),
            "stale",
            generation,
        )?;
        assert!(matches!(
            store.admit(&who, &stale).await,
            Err(StoreError::Retired)
        ));
        assert!(matches!(
            store.receipt(&who, &stale).await,
            Err(StoreError::Retired)
        ));
        generation = next;
    }

    let fresh = sub(Some(sid), "after-1200", "after-1200", generation)?;
    run_to_terminal(&store, &who, &fresh).await?;
    Ok(())
}

#[tokio::test]
async fn sessionless_workload_sustains_past_tombstone_capacity_and_rejects_retired_generation()
-> Check {
    let store = Memory::new();
    let who = owner("less-sustained")?;

    let mut generation = AdmissionGeneration::INITIAL;
    for batch in 0..3_u64 {
        for i in 0..400_u64 {
            let name = format!("sl-{batch}-{i}");
            let req = sub(None, &name, &name, generation)?;
            run_to_terminal(&store, &who, &req).await?;
        }
        let next = generation.next().ok_or("generation overflow")?;
        let removed = store.retire_sessionless_generation(&who, next).await?;
        assert!(removed >= 400);
        let stale = sub(None, &format!("sl-{batch}-0"), "stale", generation)?;
        assert!(matches!(
            store.admit(&who, &stale).await,
            Err(StoreError::Retired)
        ));
        assert!(matches!(
            store.receipt(&who, &stale).await,
            Err(StoreError::Retired)
        ));
        generation = next;
    }

    let fresh = sub(None, "less-after-1200", "less-after-1200", generation)?;
    run_to_terminal(&store, &who, &fresh).await?;
    Ok(())
}

#[tokio::test]
async fn closed_sessions_reclaim_past_max_sessions_and_reject_retired_create() -> Check {
    let store = Memory::new();
    let who = owner("closed-sustained")?;
    let gen0 = AdmissionGeneration::INITIAL;
    let gen1 = gen0.next().ok_or("overflow")?;
    let gen2 = gen1.next().ok_or("overflow")?;

    let kept_open = SessionId::new("kept-open")?;
    store
        .create_in_generation(
            &who,
            &RequestKey::new("kept-open-key")?,
            &Fingerprint::new("sess")?,
            &kept_open,
            gen0,
        )
        .await?;

    for i in 0..120_u64 {
        let sid = SessionId::new(format!("cs-0-{i}"))?;
        let key = RequestKey::new(format!("cs-0-k-{i}"))?;
        store
            .create_in_generation(&who, &key, &Fingerprint::new("sess")?, &sid, gen0)
            .await?;
        store.close(&who, &sid).await?;
    }
    let retired = store.retire_closed_sessions(&who, gen1).await?;
    assert_eq!(retired, 120);

    // Exact replay of the still-open session remains allowed in gen0.
    assert_eq!(
        store
            .create_in_generation(
                &who,
                &RequestKey::new("kept-open-key")?,
                &Fingerprint::new("sess")?,
                &kept_open,
                gen0,
            )
            .await?,
        kept_open
    );

    // Recreating a retired closed session or creating a new session in gen0 is rejected.
    assert!(matches!(
        store
            .create_in_generation(
                &who,
                &RequestKey::new("cs-0-k-0")?,
                &Fingerprint::new("sess")?,
                &SessionId::new("cs-0-0")?,
                gen0,
            )
            .await,
        Err(StoreError::Retired)
    ));
    let stale_exec = sub(Some(SessionId::new("cs-0-0")?), "exec", "exec", gen0)?;
    assert!(matches!(
        store.admit(&who, &stale_exec).await,
        Err(StoreError::Retired)
    ));

    // Subsequent generations can create well beyond MAX_SESSIONS = 128.
    for i in 0..80_u64 {
        let sid = SessionId::new(format!("cs-1-{i}"))?;
        let key = RequestKey::new(format!("cs-1-k-{i}"))?;
        store
            .create_in_generation(&who, &key, &Fingerprint::new("sess")?, &sid, gen1)
            .await?;
        store.close(&who, &sid).await?;
    }
    let retired_next = store.retire_closed_sessions(&who, gen2).await?;
    assert_eq!(retired_next, 80);
    Ok(())
}

#[tokio::test]
async fn retirement_fails_closed_while_active_or_retained_slot_is_live() -> Check {
    let who = owner("guarded")?;
    let gen0 = AdmissionGeneration::INITIAL;
    let gen1 = gen0.next().ok_or("overflow")?;

    // Active execution blocks session retirement.
    let plain = Memory::new();
    let sid = SessionId::new("guard-sess")?;
    plain
        .create_in_generation(
            &who,
            &RequestKey::new("gs-k")?,
            &Fingerprint::new("sess")?,
            &sid,
            gen0,
        )
        .await?;
    let active = sub(Some(sid.clone()), "active", "active", gen0)?;
    assert_eq!(
        plain.admit(&who, &active).await?,
        Admission::Fresh(active.execution().clone())
    );
    assert!(matches!(
        plain.retire_session_generation(&who, &sid, gen1).await,
        Err(StoreError::Conflict)
    ));
    let started = plain
        .change(&who, active.execution(), Revision::new(0), Change::Start)
        .await?;
    let _ = plain
        .change(
            &who,
            active.execution(),
            started.revision(),
            Change::Settle(Outcome::Completed),
        )
        .await?;
    assert_eq!(plain.retire_session_generation(&who, &sid, gen1).await?, 1);

    // Live Ready retained result blocks sessionless retirement until TTL expires.
    let limits = ResultLimits::new(
        NonZeroUsize::new(1024).ok_or("nz")?,
        NonZeroUsize::new(1024).ok_or("nz")?,
        NonZeroUsize::new(4).ok_or("nz")?,
        NonZeroUsize::new(4).ok_or("nz")?,
    )?;
    let store = Memory::with_result_budgets(limits);
    let stop = CancellationToken::new();
    let (sup, worker) = Supervisor::start(
        store,
        &who,
        NonZeroUsize::new(2).ok_or("nz")?,
        NonZeroUsize::new(16).ok_or("nz")?,
        stop.clone(),
    )
    .await?;

    let policy = RetentionPolicy::new(
        ResultContract::new("test.json", NonZeroU32::new(1).ok_or("nz")?)?,
        ResultLifetime::Elapsed(NonZeroU64::new(40).ok_or("nz")?),
        NonZeroUsize::new(64).ok_or("nz")?,
    );
    let req = sub(None, "ret-live", "ret-live", gen0)?.retaining(policy, |value: &[u8], out| {
        let len = value.len();
        out.get_mut(..len)
            .ok_or("short buffer")?
            .copy_from_slice(value);
        Ok::<usize, &str>(len)
    })?;
    let (admission, _) = admit_behavior(&sup, &who, req, |_, _, _| {
        Ok::<_, std::convert::Infallible>(async { b"ok".as_slice() })
    })
    .await?;
    assert!(matches!(admission, Admission::Fresh(_)));
    let id = ExecutionId::new("ret-live")?;
    let observer = sup.observations();
    let mut cursor = Cursor::new(0);
    while let Some((next, _)) = observer.next(&who, &id, cursor).await? {
        cursor = next;
    }

    // Still within TTL: retirement must fail closed with Conflict.
    assert!(matches!(
        sup.retire_sessionless_generation(&who, gen1).await,
        Err(SupervisionError::Conflict)
    ));
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(sup.retire_sessionless_generation(&who, gen1).await?, 1);

    stop.cancel();
    let _ = worker.await?;
    Ok(())
}

#[tokio::test]
async fn retire_scope_reclaims_all_state_and_rejects_prior_generations() -> Check {
    let store = Memory::new();
    let who = owner("scope-owner")?;
    let other = owner("other-owner")?;
    let gen0 = AdmissionGeneration::INITIAL;
    let gen1 = gen0.next().ok_or("overflow")?;

    let sid = SessionId::new("s-owner")?;
    store
        .create_in_generation(
            &who,
            &RequestKey::new("k-owner")?,
            &Fingerprint::new("sess")?,
            &sid,
            gen0,
        )
        .await?;
    run_to_terminal(&store, &who, &sub(Some(sid.clone()), "e1", "e1", gen0)?).await?;
    run_to_terminal(&store, &who, &sub(None, "e2", "e2", gen0)?).await?;

    let other_sid = SessionId::new("s-other")?;
    store
        .create_in_generation(
            &other,
            &RequestKey::new("k-other")?,
            &Fingerprint::new("sess")?,
            &other_sid,
            gen0,
        )
        .await?;
    run_to_terminal(&store, &other, &sub(Some(other_sid), "eo", "eo", gen0)?).await?;

    // Retired scope removes all state of `who` (1 session + 2 executions).
    assert_eq!(store.retire_scope(&who, gen1).await?, 3);
    assert!(!store.exists(&who, &sid).await?);
    assert!(matches!(
        store
            .create_in_generation(
                &who,
                &RequestKey::new("k-new")?,
                &Fingerprint::new("sess")?,
                &SessionId::new("s-new")?,
                gen0,
            )
            .await,
        Err(StoreError::Retired)
    ));
    assert!(matches!(
        store.admit(&who, &sub(None, "e3", "e3", gen0)?).await,
        Err(StoreError::Retired)
    ));

    // Other owner is completely unaffected.
    assert!(store.exists(&other, &SessionId::new("s-other")?).await?);
    assert_eq!(
        store
            .admit(
                &other,
                &sub(Some(SessionId::new("s-other")?), "eo", "eo", gen0)?
            )
            .await?,
        Admission::Replay(ExecutionId::new("eo")?)
    );
    Ok(())
}

#[tokio::test]
async fn generation_floor_regression_and_overflow_are_rejected_explicitly() -> Check {
    assert_eq!(AdmissionGeneration::new(u64::MAX).next(), None);

    let store = Memory::new();
    let who = owner("regression")?;
    let gen0 = AdmissionGeneration::INITIAL;
    let gen2 = AdmissionGeneration::new(2);
    let gen1 = AdmissionGeneration::new(1);

    let sid = SessionId::new("reg-sess")?;
    store
        .create_in_generation(
            &who,
            &RequestKey::new("reg-key")?,
            &Fingerprint::new("sess")?,
            &sid,
            gen0,
        )
        .await?;

    assert_eq!(store.retire_session_generation(&who, &sid, gen2).await?, 0);
    assert!(matches!(
        store.retire_session_generation(&who, &sid, gen1).await,
        Err(StoreError::Conflict)
    ));
    assert_eq!(store.retire_sessionless_generation(&who, gen2).await?, 0);
    assert!(matches!(
        store.retire_sessionless_generation(&who, gen1).await,
        Err(StoreError::Conflict)
    ));
    assert_eq!(store.retire_closed_sessions(&who, gen2).await?, 0);
    assert!(matches!(
        store.retire_closed_sessions(&who, gen1).await,
        Err(StoreError::Conflict)
    ));
    assert_eq!(store.retire_scope(&who, gen2).await?, 1);
    assert!(matches!(
        store.retire_scope(&who, gen1).await,
        Err(StoreError::Conflict)
    ));
    Ok(())
}

#[tokio::test]
async fn supervisor_retirement_boundary_propagates_retired_error() -> Check {
    let who = owner("sup-retire")?;
    let store = Memory::new();
    let stop = CancellationToken::new();
    let (sup, worker) = Supervisor::start(
        store,
        &who,
        NonZeroUsize::new(2).ok_or("nz")?,
        NonZeroUsize::new(16).ok_or("nz")?,
        stop.clone(),
    )
    .await?;

    let gen0 = AdmissionGeneration::INITIAL;
    let gen1 = gen0.next().ok_or("overflow")?;
    let sid = SessionId::new("sup-sess")?;
    sup.create_in_generation(
        &who,
        &RequestKey::new("sup-k")?,
        &Fingerprint::new("sess")?,
        &sid,
        None,
        gen0,
    )
    .await?;
    assert_eq!(sup.retire_scope(&who, gen1).await?, 1);

    let err = sup
        .create_in_generation(
            &who,
            &RequestKey::new("sup-k-stale")?,
            &Fingerprint::new("sess")?,
            &SessionId::new("sup-sess-2")?,
            None,
            gen0,
        )
        .await;
    assert!(matches!(err, Err(SupervisionError::Retired)));

    stop.cancel();
    let _ = worker.await?;
    Ok(())
}
