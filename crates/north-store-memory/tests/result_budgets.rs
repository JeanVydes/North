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

#[test]
fn invalid_budgets_are_rejected() {
    let two = NonZeroUsize::new(2).expect("nonzero constant");
    assert!(ResultLimits::new(two, NonZeroUsize::MIN, NonZeroUsize::MIN, two).is_err());
    assert!(ResultLimits::new(two, two, two, NonZeroUsize::MIN).is_err());
}
