//! Same last-slot, replay and crash-release oracle on all relational engines.
use super::{RelationalStore, Test, actor, policy, proposal};
use north_runtime::{
    Admission, Change, Outcome, Owner, ResultContract, ResultTtl, RetentionPolicy, Snapshot, State,
    Store, StoreError, Submission,
};

pub(super) async fn verify(store: &RelationalStore) -> Test {
    let first = actor("quota", "first")?;
    let second = actor("quota", "second")?;
    let third = actor("other-principal", "first")?;
    let policy = policy()?;
    verify_profile(store, &first, &policy).await?;
    let mut left = fill(store, &first, "left", &policy).await?;
    let mut right = fill(store, &second, "right", &policy).await?;
    let left_a = proposal("left-a", &policy)?;
    let left_b = proposal("left-b", &policy)?;
    let index = race(store, (&first, &left_a), (&first, &left_b)).await?;
    left.push(if index {
        left_a.clone()
    } else {
        left_b.clone()
    });
    let overflow = if index { left_b } else { left_a };
    assert_no_admission(store, &first, &overflow).await?;

    let right_a = proposal("right-a", &policy)?;
    let third_a = proposal("third-a", &policy)?;
    let index = race(store, (&second, &right_a), (&third, &third_a)).await?;
    let (winner, winning_request, loser, losing_request) = if index {
        (&second, &right_a, &third, &third_a)
    } else {
        (&third, &third_a, &second, &right_a)
    };
    assert_no_admission(store, loser, losing_request).await?;
    replay_then_recover(store, winner, winning_request, &policy).await?;
    assert_eq!(
        store.admit(loser, losing_request).await?,
        Admission::Fresh(losing_request.execution().clone())
    );
    clear(store, loser, losing_request).await?;
    for (owner, items) in [(&first, &mut left), (&second, &mut right)] {
        for item in items {
            clear(store, owner, item).await?;
        }
    }
    Ok(())
}

async fn verify_profile(
    store: &RelationalStore,
    owner: &Owner,
    supported: &RetentionPolicy,
) -> Test {
    let work = proposal("policy-width", supported)?;
    let wider = RetentionPolicy::new(
        supported.contract().clone(),
        supported.ttl(),
        supported.max_encoded_bytes().saturating_add(1),
    );
    let incompatible = work.clone().with_retention(wider);
    assert!(matches!(
        store.admit(owner, &incompatible).await,
        Err(StoreError::Limit)
    ));
    assert_eq!(store.receipt(owner, &incompatible).await?, None);
    let long = work.clone().with_retention(RetentionPolicy::new(
        supported.contract().clone(),
        ResultTtl::new(86_400_001)?,
        supported.max_encoded_bytes(),
    ));
    assert!(matches!(
        store.admit(owner, &long).await,
        Err(StoreError::Limit)
    ));
    assert_eq!(
        store.admit(owner, &work).await?,
        Admission::Fresh(work.execution().clone())
    );
    assert!(matches!(
        store.receipt(owner, &incompatible).await,
        Err(StoreError::Conflict)
    ));
    assert!(matches!(
        store.admit(owner, &incompatible).await,
        Err(StoreError::Conflict)
    ));
    assert_eq!(
        store.admit(owner, &work).await?,
        Admission::Replay(work.execution().clone())
    );
    clear(store, owner, &work).await
}

async fn fill(
    store: &RelationalStore,
    owner: &Owner,
    prefix: &str,
    policy: &RetentionPolicy,
) -> Result<Vec<Submission>, Box<dyn std::error::Error>> {
    let mut items = Vec::new();
    for index in 1..crate::retained::V5_OWNER_SLOTS {
        let item = proposal(&format!("{prefix}-{index}"), policy)?;
        assert_eq!(
            store.admit(owner, &item).await?,
            Admission::Fresh(item.execution().clone())
        );
        items.push(item);
    }
    Ok(items)
}

async fn race(
    store: &RelationalStore,
    first: (&Owner, &Submission),
    second: (&Owner, &Submission),
) -> Result<bool, Box<dyn std::error::Error>> {
    let (a, b) = tokio::join!(
        store.admit(first.0, first.1),
        store.admit(second.0, second.1)
    );
    match (a, b) {
        (Ok(Admission::Fresh(id)), Err(StoreError::ResultCapacity))
            if &id == first.1.execution() =>
        {
            Ok(true)
        }
        (Err(StoreError::ResultCapacity), Ok(Admission::Fresh(id)))
            if &id == second.1.execution() =>
        {
            Ok(false)
        }
        other => Err(format!(
            "expected one definite reservation and one quota refusal, got {other:?}"
        )
        .into()),
    }
}

async fn assert_no_admission(store: &RelationalStore, owner: &Owner, work: &Submission) -> Test {
    assert_eq!(store.receipt(owner, work).await?, None);
    assert!(matches!(
        store.snapshot(owner, work.execution()).await,
        Err(StoreError::Missing)
    ));
    Ok(())
}

async fn replay_then_recover(
    store: &RelationalStore,
    owner: &Owner,
    work: &Submission,
    policy: &RetentionPolicy,
) -> Test {
    assert_eq!(
        store.admit(owner, work).await?,
        Admission::Replay(work.execution().clone())
    );
    let other_policy = RetentionPolicy::new(
        policy.contract().clone(),
        ResultTtl::new(1)?,
        crate::retained::V5_MAX_BYTES,
    );
    let changed = work.clone().with_retention(other_policy);
    assert!(matches!(
        store.admit(owner, &changed).await,
        Err(StoreError::Conflict)
    ));
    assert!(matches!(
        store.receipt(owner, &changed).await,
        Err(StoreError::Conflict)
    ));
    let different_contract = RetentionPolicy::new(
        ResultContract::new(
            super::ENCODING,
            std::num::NonZeroU32::new(2).ok_or("invalid fixture version")?,
        )?,
        policy.ttl(),
        crate::retained::V5_MAX_BYTES,
    );
    let changed = work.clone().with_retention(different_contract);
    assert!(matches!(
        store.admit(owner, &changed).await,
        Err(StoreError::Conflict)
    ));
    let started = store
        .change(
            owner,
            work.execution(),
            Snapshot::admitted().revision(),
            Change::Start,
        )
        .await?;
    let ended = store
        .change(owner, work.execution(), started.revision(), Change::Recover)
        .await?;
    assert_eq!(ended.state(), State::Terminal(Outcome::Indeterminate));
    assert_eq!(
        store.admit(owner, work).await?,
        Admission::Replay(work.execution().clone())
    );
    Ok(())
}

async fn clear(store: &RelationalStore, owner: &Owner, work: &Submission) -> Test {
    let settled = store
        .change(
            owner,
            work.execution(),
            Snapshot::admitted().revision(),
            Change::Recover,
        )
        .await?;
    assert_eq!(settled.state(), State::Terminal(Outcome::Cancelled));
    Ok(())
}
