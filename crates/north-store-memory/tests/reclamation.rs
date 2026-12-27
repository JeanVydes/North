//! Regression tests for bounded reclamation of closed-session terminal records in [`Memory`].
use north_runtime::{
    Admission, Change, ExecutionId, Fingerprint, Outcome, Owner, PrincipalId, RequestKey, Revision,
    ScopeId, SessionId, State, Store, StoreError, Submission,
};
use north_store_memory::Memory;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn owner() -> Check<Owner> {
    Ok(Owner::new(
        PrincipalId::new("reader")?,
        ScopeId::new("scope")?,
    ))
}

fn sub(session: Option<SessionId>, key: &str, id: &str) -> Check<Submission> {
    Ok(Submission::new(
        session,
        RequestKey::new(key)?,
        Fingerprint::new("exact")?,
        ExecutionId::new(id)?,
    ))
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
async fn closed_session_terminal_records_reclaim_oldest_first_without_touching_live_receipts()
-> Check {
    let store = Memory::new();
    let who = owner()?;

    let kept_less = sub(None, "kept-less", "kept-less")?;
    run_to_terminal(&store, &who, &kept_less).await?;

    let live_session = SessionId::new("live-session")?;
    store
        .create(
            &who,
            &RequestKey::new("live-key")?,
            &Fingerprint::new("sess")?,
            &live_session,
        )
        .await?;
    let live_exec = sub(Some(live_session.clone()), "live-exec", "live-exec")?;
    assert_eq!(
        store.admit(&who, &live_exec).await?,
        Admission::Fresh(live_exec.execution().clone())
    );

    // Run 160 terminal executions across 4 closed sessions (> MAX_EXECUTIONS = 128).
    let mut first_closed_id = None;
    for batch in 0..4_u32 {
        let sid = SessionId::new(format!("closed-{batch}"))?;
        store
            .create(
                &who,
                &RequestKey::new(format!("closed-key-{batch}"))?,
                &Fingerprint::new("sess")?,
                &sid,
            )
            .await?;
        for i in 0..40_u32 {
            let name = format!("b{batch}-e{i}");
            let req = sub(Some(sid.clone()), &name, &name)?;
            if first_closed_id.is_none() {
                first_closed_id = Some(req.execution().clone());
            }
            run_to_terminal(&store, &who, &req).await?;
        }
        store.close(&who, &sid).await?;
    }

    // Oldest closed-session terminal record was reclaimed.
    let oldest = first_closed_id.ok_or("missing oldest id")?;
    assert!(matches!(
        store.snapshot(&who, &oldest).await,
        Err(StoreError::Missing)
    ));

    // Sessionless terminal receipt and open-session active record are both preserved.
    assert_eq!(
        store.admit(&who, &kept_less).await?,
        Admission::Replay(kept_less.execution().clone())
    );
    assert_eq!(
        store.snapshot(&who, live_exec.execution()).await?.state(),
        State::Admitted
    );
    Ok(())
}

#[tokio::test]
async fn open_session_terminal_records_compact_without_losing_identity() -> Check {
    let store = Memory::new();
    let who = owner()?;
    let sid = SessionId::new("open-full")?;
    store
        .create(
            &who,
            &RequestKey::new("open-full-key")?,
            &Fingerprint::new("sess")?,
            &sid,
        )
        .await?;
    for i in 0..200_u32 {
        let name = format!("open-{i}");
        let req = sub(Some(sid.clone()), &name, &name)?;
        run_to_terminal(&store, &who, &req).await?;
    }
    // Capacity is not permanently exhausted even though session remains open.
    let extra = sub(Some(sid.clone()), "extra", "extra")?;
    assert!(matches!(
        store.admit(&who, &extra).await?,
        Admission::Fresh(_)
    ));
    // Compacted records must not become fresh work.
    assert_eq!(
        store
            .admit(&who, &sub(Some(sid), "open-0", "open-0")?)
            .await?,
        Admission::Replay(ExecutionId::new("open-0")?)
    );
    Ok(())
}

#[tokio::test]
async fn sessionless_terminal_records_reclaim_without_becoming_fresh_work() -> Check {
    let store = Memory::new();
    let who = owner()?;
    let first = sub(None, "k0", "e0")?;
    run_to_terminal(&store, &who, &first).await?;
    // Fill table beyond MAX_EXECUTIONS with sessionless terminal work.
    for i in 1..200_u32 {
        let req = sub(None, &format!("k{i}"), &format!("e{i}"))?;
        run_to_terminal(&store, &who, &req).await?;
    }
    // Oldest record was reclaimed for capacity, but replay must not become fresh work.
    match store.admit(&who, &first).await? {
        Admission::Replay(id) => assert_eq!(&id, first.execution()),
        Admission::Fresh(_) => return Err("reclaimed record became fresh work".into()),
    }
    // New work is still admitted (capacity not permanently exhausted).
    let fresh = sub(None, "fresh-after-reclaim", "fresh-after-reclaim")?;
    assert!(matches!(
        store.admit(&who, &fresh).await?,
        Admission::Fresh(_)
    ));
    Ok(())
}

#[tokio::test]
async fn repeated_sessionless_cycles_exceed_record_capacity_without_exhaustion() -> Check {
    let store = Memory::new();
    let who = owner()?;
    // 3x MAX_EXECUTIONS cycles: proves capacity is not permanently exhausted.
    for i in 0..384_u32 {
        let req = sub(None, &format!("cycle-{i}"), &format!("exec-{i}"))?;
        run_to_terminal(&store, &who, &req).await?;
    }
    // A fresh admission still works.
    let fresh = sub(None, "fresh-after-cycles", "fresh-after-cycles")?;
    assert!(matches!(
        store.admit(&who, &fresh).await?,
        Admission::Fresh(_)
    ));
    // An old compacted key must not become fresh work.
    let old = sub(None, "cycle-0", "exec-0")?;
    match store.admit(&who, &old).await? {
        Admission::Replay(id) => assert_eq!(&id, old.execution()),
        Admission::Fresh(_) => return Err("compacted record became fresh work".into()),
    }
    Ok(())
}

#[tokio::test]
async fn session_scoped_cycles_exceed_tombstone_capacity_without_exhaustion() -> Check {
    let store = Memory::new();
    let who = owner()?;
    // Exceeds MAX_TOMBSTONES (1024) multiple times via closed-session lifecycle.
    // Uses bounded session count (sessions themselves are not reclaimed in Block 3).
    for sidx in 0..20_u32 {
        let sid = SessionId::new(format!("s{sidx}"))?;
        store
            .create(
                &who,
                &RequestKey::new(format!("sk{sidx}"))?,
                &Fingerprint::new("sess")?,
                &sid,
            )
            .await?;
        for i in 0..150_u32 {
            let n = sidx * 1000 + i;
            let req = sub(Some(sid.clone()), &format!("k{n}"), &format!("e{n}"))?;
            run_to_terminal(&store, &who, &req).await?;
        }
        store.close(&who, &sid).await?;
    }
    // Fresh admission still works after sustained cycles.
    let fresh_sid = SessionId::new("fresh-s")?;
    store
        .create(
            &who,
            &RequestKey::new("fresh-sk")?,
            &Fingerprint::new("sess")?,
            &fresh_sid,
        )
        .await?;
    let fresh = sub(Some(fresh_sid), "fresh-k", "fresh-e")?;
    assert!(matches!(
        store.admit(&who, &fresh).await?,
        Admission::Fresh(_)
    ));
    Ok(())
}

#[tokio::test]
async fn sessionless_tombstone_exhaustion_fails_explicitly_without_fresh_reexecution() -> Check {
    let store = Memory::new();
    let who = owner()?;
    // Fill and force compaction beyond tombstone bound.
    for i in 0..2000_u32 {
        let req = sub(None, &format!("k{i}"), &format!("e{i}"))?;
        match store.admit(&who, &req).await {
            Ok(Admission::Fresh(id)) => {
                assert_eq!(&id, req.execution());
                let active = store
                    .change(&who, &id, Revision::new(0), Change::Start)
                    .await
                    .map_err(|e| format!("{e}"))?;
                let done = store
                    .change(
                        &who,
                        &id,
                        active.revision(),
                        Change::Settle(Outcome::Completed),
                    )
                    .await
                    .map_err(|e| format!("{e}"))?;
                assert_eq!(done.state(), State::Terminal(Outcome::Completed));
            }
            Ok(Admission::Replay(_)) => {
                return Err("unexpected replay for fresh key".into());
            }
            Err(north_runtime::StoreError::Limit) => {
                // Explicit limit - no fresh re-execution, no silent overwrite.
                let old = sub(None, "k0", "e0")?;
                match store.admit(&who, &old).await.map_err(|e| format!("{e}"))? {
                    Admission::Replay(id) => assert_eq!(&id, old.execution()),
                    Admission::Fresh(_) => {
                        return Err("reclaimed/compacted identity became fresh work".into());
                    }
                }
                return Ok(());
            }
            Err(e) => return Err(format!("{e}").into()),
        }
    }
    // If we got here, capacity was sufficient; still verify no fresh re-execution.
    let old = sub(None, "k0", "e0")?;
    match store.admit(&who, &old).await.map_err(|e| format!("{e}"))? {
        Admission::Replay(id) => assert_eq!(&id, old.execution()),
        Admission::Fresh(_) => return Err("identity became fresh work".into()),
    }
    Ok(())
}
