//! Guard, scope, regression, overflow, and supervisor boundary tests for reclamation.

use std::{
    num::{NonZeroU32, NonZeroU64, NonZeroUsize},
    time::Duration,
};

use north_runtime::{
    Admission, AdmissionGeneration, Change, Cursor, ExecutionId, Fingerprint, Outcome, RequestKey,
    ResultContract, ResultLifetime, RetentionPolicy, Revision, SessionId, Store, StoreError,
    supervisor::{SupervisionError, Supervisor, admit_behavior},
};
use north_store_memory::{Memory, ResultLimits};
use tokio_util::sync::CancellationToken;

use super::{Check, owner, run_to_terminal, sub};

#[tokio::test]
async fn retirement_fails_closed_while_active_or_retained_slot_is_live() -> Check {
    let who = owner("guarded")?;
    let gen0 = AdmissionGeneration::INITIAL;
    let gen1 = gen0.next().ok_or("overflow")?;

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
