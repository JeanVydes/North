//! Result-count budgets are shared across sessions and do not block exact replays.
use north_runtime::{
    Admission, Change, ExecutionId, Fingerprint, Outcome, Owner, PrincipalId, RequestKey,
    ResultContract, ResultLifetime, RetentionPolicy, Revision, ScopeId, SessionId, Store,
    StoreError, Submission,
};
use north_store_memory::{Memory, ResultLimits};
use std::{
    error::Error,
    num::{NonZeroU32, NonZeroU64, NonZeroUsize},
};

type Check<T = ()> = Result<T, Box<dyn Error>>;

fn owner(name: &str) -> Check<Owner> {
    Ok(Owner::new(PrincipalId::new(name)?, ScopeId::new("scope")?))
}

fn request(name: &str, session: Option<SessionId>) -> Check<Submission> {
    let lifetime = if session.is_some() {
        ResultLifetime::ElapsedOrSessionClose(NonZeroU64::MAX)
    } else {
        ResultLifetime::Elapsed(NonZeroU64::MAX)
    };
    let policy = RetentionPolicy::new(
        ResultContract::new("test", NonZeroU32::MIN)?,
        lifetime,
        NonZeroUsize::MIN,
    );
    Ok(Submission::new(
        session,
        RequestKey::new(name)?,
        Fingerprint::new("fp")?,
        ExecutionId::new(name)?,
    )
    .with_retention(policy)?)
}

#[tokio::test]
async fn count_limits_apply_across_sessions_and_replays_do_not_reserve() -> Check {
    let owner_bytes = NonZeroUsize::new(16).ok_or("invalid budget")?;
    let total_bytes = NonZeroUsize::new(32).ok_or("invalid budget")?;
    let two = NonZeroUsize::new(2).ok_or("invalid budget")?;
    let memory = Memory::with_result_budgets(ResultLimits::new(
        owner_bytes,
        total_bytes,
        NonZeroUsize::MIN,
        two,
    )?);
    let alice = owner("alice")?;
    let bob = owner("bob")?;
    let carol = owner("carol")?;
    let session = SessionId::new("session")?;
    let other_session = SessionId::new("other-session")?;
    memory
        .create(
            &alice,
            &RequestKey::new("create")?,
            &Fingerprint::new("fp")?,
            &session,
        )
        .await?;
    memory
        .create(
            &alice,
            &RequestKey::new("create-other")?,
            &Fingerprint::new("fp")?,
            &other_session,
        )
        .await?;
    let first = request("first", Some(session))?;
    assert_eq!(
        memory.admit(&alice, &first).await?,
        Admission::Fresh(first.execution().clone())
    );
    assert!(matches!(
        memory
            .admit(&alice, &request("other", Some(other_session))?)
            .await,
        Err(StoreError::Limit)
    ));
    let second = request("second", None)?;
    assert!(matches!(
        memory.admit(&bob, &second).await?,
        Admission::Fresh(_)
    ));
    assert!(matches!(
        memory.admit(&carol, &request("third", None)?).await,
        Err(StoreError::Limit)
    ));
    assert_eq!(
        memory.admit(&alice, &first).await?,
        Admission::Replay(first.execution().clone())
    );
    let started = memory
        .change(&alice, first.execution(), Revision::new(0), Change::Start)
        .await?;
    memory
        .change(
            &alice,
            first.execution(),
            started.revision(),
            Change::Settle(Outcome::Failed),
        )
        .await?;
    assert!(matches!(
        memory.admit(&carol, &request("third", None)?).await?,
        Admission::Fresh(_)
    ));
    assert_eq!(
        memory.admit(&alice, &first).await?,
        Admission::Replay(first.execution().clone())
    );
    Ok(())
}

#[tokio::test]
async fn two_distinct_requests_racing_for_the_last_slot_admit_exactly_one() -> Check {
    use std::sync::Arc;
    let limits = ResultLimits::new(
        NonZeroUsize::MIN,
        NonZeroUsize::MIN,
        NonZeroUsize::MIN,
        NonZeroUsize::MIN,
    )?;
    let memory = Arc::new(Memory::with_result_budgets(limits));
    let alice = owner("alice")?;
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let mut handles = Vec::new();
    for key in ["race-a", "race-b"] {
        let store = Arc::clone(&memory);
        let who = alice.clone();
        let start = Arc::clone(&barrier);
        handles.push(tokio::spawn(async move {
            let sub = request(key, None).map_err(|e| e.to_string())?;
            start.wait().await;
            store.admit(&who, &sub).await.map_err(|e| format!("{e:?}"))
        }));
    }
    let mut fresh = 0usize;
    let mut limited = 0usize;
    for handle in handles {
        match handle.await? {
            Ok(Admission::Fresh(_)) => fresh = fresh.saturating_add(1),
            Err(err) if err == format!("{:?}", StoreError::<std::convert::Infallible>::Limit) => {
                limited = limited.saturating_add(1);
            }
            other => return Err(format!("unexpected race outcome: {other:?}").into()),
        }
    }
    assert_eq!((fresh, limited), (1, 1));
    Ok(())
}

fn encode_one(value: u8, bytes: &mut [u8]) -> Result<usize, ()> {
    *bytes.first_mut().ok_or(())? = value;
    Ok(1)
}

fn byte_policy(session: bool) -> Check<RetentionPolicy> {
    let lifetime = if session {
        ResultLifetime::ElapsedOrSessionClose(NonZeroU64::MAX)
    } else {
        ResultLifetime::Elapsed(NonZeroU64::MAX)
    };
    Ok(RetentionPolicy::new(
        ResultContract::new("test", NonZeroU32::MIN)?,
        lifetime,
        NonZeroUsize::MIN,
    ))
}

#[tokio::test]
async fn repeated_close_is_idempotent_and_preserves_terminal_evidence() -> Check {
    use north_runtime::{
        Cursor, Observation,
        supervisor::{SupervisionError, Supervisor, admit_behavior},
    };
    use tokio_util::sync::CancellationToken;

    let limits = ResultLimits::new(
        NonZeroUsize::MIN,
        NonZeroUsize::MIN,
        NonZeroUsize::MIN,
        NonZeroUsize::MIN,
    )?;
    let alice = owner("alice")?;
    let stop = CancellationToken::new();
    let (s, worker) = Supervisor::start(
        Memory::with_result_budgets(limits),
        &alice,
        NonZeroUsize::MIN,
        NonZeroUsize::MIN,
        stop.clone(),
    )
    .await?;
    let session = s
        .create(
            &alice,
            &RequestKey::new("create")?,
            &Fingerprint::new("fp")?,
            &SessionId::new("repeatable")?,
            None,
        )
        .await?;
    let sub = Submission::new(
        Some(session.clone()),
        RequestKey::new("done")?,
        Fingerprint::new("fp")?,
        ExecutionId::new("done")?,
    )
    .retaining(byte_policy(true)?, encode_one)?;
    let (Admission::Fresh(id), None) = admit_behavior(&s, &alice, sub, |_, _, _| {
        Ok::<_, ()>(std::future::ready(7_u8))
    })
    .await?
    else {
        return Err("expected fresh retained execution".into());
    };
    let mut cursor = Cursor::new(0);
    loop {
        let (at, event) = s
            .observations()
            .next(&alice, &id, cursor)
            .await?
            .ok_or("missing terminal")?;
        if let Observation::Terminal(outcome) = event {
            assert_eq!(outcome, Outcome::Completed);
            break;
        }
        cursor = at;
    }
    s.close(&alice, &session).await?;
    s.close(&alice, &session).await?;
    // Capacity freed by the first close is usable exactly once, never double-freed.
    let next = request("next", None)?.retaining(byte_policy(false)?, encode_one)?;
    let (Admission::Fresh(_), None) = admit_behavior(&s, &alice, next, |_, _, _| {
        Ok::<_, ()>(std::future::ready(9_u8))
    })
    .await?
    else {
        return Err("expected fresh execution after close".into());
    };
    let overflow = request("overflow", None)?.retaining(byte_policy(false)?, encode_one)?;
    assert!(matches!(
        admit_behavior(&s, &alice, overflow, |_, _, _| {
            Ok::<_, ()>(std::future::ready(1_u8))
        })
        .await,
        Err(SupervisionError::Limit)
    ));
    stop.cancel();
    worker.await??;
    Ok(())
}

#[test]
fn invalid_budgets_are_rejected() {
    let two = NonZeroUsize::new(2).expect("nonzero constant");
    assert!(ResultLimits::new(two, NonZeroUsize::MIN, NonZeroUsize::MIN, two).is_err());
    assert!(ResultLimits::new(two, two, two, NonZeroUsize::MIN).is_err());
}
