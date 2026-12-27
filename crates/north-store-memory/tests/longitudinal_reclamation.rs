//! Regression tests for bounded, monotonic generation-based reclamation in [`Memory`].

#[path = "longitudinal_reclamation/frontiers.rs"]
mod frontiers;
#[path = "longitudinal_reclamation/guards.rs"]
mod guards;

use north_runtime::{
    Admission, AdmissionGeneration, Change, ExecutionId, Fingerprint, Outcome, Owner, PrincipalId,
    RequestKey, Revision, ScopeId, SessionId, State, Store, StoreError, Submission,
};
use north_store_memory::Memory;

pub(crate) type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

pub(crate) fn owner(name: &str) -> Check<Owner> {
    Ok(Owner::new(PrincipalId::new(name)?, ScopeId::new("scope")?))
}

pub(crate) fn sub(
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

pub(crate) async fn run_to_terminal(store: &Memory, who: &Owner, req: &Submission) -> Check {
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
    assert_eq!(store.retire_closed_sessions(&who, gen1).await?, 120);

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
    assert_eq!(store.retire_closed_sessions(&who, gen2).await?, 80);
    Ok(())
}
