//! Deterministic expiry and scope witness on each real relational engine.
use north_runtime::{
    Change, EncodedResult, ExecutionId, Fingerprint, Owner, PrincipalId, RequestKey,
    ResultContract, ResultTtl, RetentionPolicy, ScopeId, SessionId, Snapshot, Store, Submission,
};
use std::num::NonZeroU32;

use super::{
    RelationalStore, RetainedStatus, StoreError, UtcMillis, View, bound, consistent_read, epoch,
    read,
};
use crate::{ResultOf, identity, owner_keys};
use sea_orm::ConnectionTrait;

type Test = Result<(), Box<dyn std::error::Error>>;

pub(crate) async fn verify_clock_floor(store: &RelationalStore) -> Test {
    let owner = actor("clock-floor")?;
    let other = actor("clock-foreign")?;
    let a = seed(store, &owner, "clock-a", None).await?;
    let b = seed(store, &owner, "clock-b", None).await?;
    let c = seed(store, &owner, "clock-c", None).await?;
    let closed = seed_closed(store, &owner).await?;
    let corrupt = seed(store, &owner, "clock-corrupt", None).await?;
    let impossible = seed(store, &owner, "clock-impossible", None).await?;
    for (id, deadline) in [(&a, 100), (&b, 150), (&c, 300), (&closed.1, 100)] {
        set_deadline(store, &owner, id, at(deadline).get()).await?;
    }
    clear_retained_payload(store, &owner, &corrupt).await?;
    set_deadline(store, &owner, &impossible, 119_999).await?;
    set_floor(store, None).await?;
    assert!(matches!(
        sample(store, &other, None, &a, 500).await,
        Err(StoreError::Missing)
    ));
    assert!(matches!(
        sample(store, &owner, Some(&closed.0), &closed.1, 500).await,
        Err(StoreError::Missing)
    ));
    assert!(matches!(
        sample(store, &owner, None, &corrupt, 500).await,
        Err(StoreError::Corrupt)
    ));
    reject_impossible_deadline(store, &owner, &impossible).await?;
    assert_eq!(floor(store).await?, None);
    already_covered_deadline(store, &owner, &a).await?;
    set_floor(store, None).await?;

    assert_eq!(
        sample(store, &owner, None, &a, 200).await?,
        RetainedStatus::Expired
    );
    assert_eq!(floor(store).await?, Some(at(200)));
    assert_eq!(
        sample(store, &owner, None, &b, 125).await?,
        RetainedStatus::Expired
    );
    assert!(matches!(
        sample(store, &owner, None, &c, 125).await,
        Err(StoreError::ClockRollback)
    ));
    assert!(matches!(
        sample(store, &owner, None, &c, 250).await?,
        RetainedStatus::Ready(_)
    ));
    assert_eq!(floor(store).await?, Some(at(200)));
    Ok(())
}

async fn reject_impossible_deadline(
    store: &RelationalStore,
    owner: &Owner,
    id: &ExecutionId,
) -> Test {
    for existing in [None, Some(150)] {
        set_floor(store, existing).await?;
        assert!(matches!(
            sample(store, owner, None, id, 500).await,
            Err(StoreError::Corrupt)
        ));
        assert_eq!(floor(store).await?, existing.map(at));
    }
    set_floor(store, None).await?;
    Ok(())
}

async fn already_covered_deadline(store: &RelationalStore, owner: &Owner, a: &ExecutionId) -> Test {
    let tx = consistent_read(&store.db).await?;
    let View::FirstExpiry(proof) = read(&tx, owner, None, a, None, at(200)).await? else {
        return Err("first expiry evidence missing".into());
    };
    tx.commit().await?;
    set_floor(store, Some(150)).await?;
    assert_eq!(
        store.confirm_expiry(owner, None, a, proof).await?,
        RetainedStatus::Expired
    );
    assert_eq!(floor(store).await?, Some(at(200)));
    Ok(())
}

fn actor(principal: &str) -> Result<Owner, Box<dyn std::error::Error>> {
    Ok(Owner::new(
        PrincipalId::new(principal)?,
        ScopeId::new("retained-clock")?,
    ))
}

async fn seed_closed(
    store: &RelationalStore,
    owner: &Owner,
) -> Result<(SessionId, ExecutionId), Box<dyn std::error::Error>> {
    let session = SessionId::new("clock-closed-session")?;
    let _ = store
        .create(
            owner,
            &RequestKey::new("clock-closed")?,
            &Fingerprint::new("clock-closed")?,
            &session,
        )
        .await?;
    let id = seed(store, owner, "clock-closed-work", Some(session.clone())).await?;
    store.close(owner, &session).await?;
    Ok((session, id))
}

async fn seed(
    store: &RelationalStore,
    owner: &Owner,
    name: &str,
    session: Option<SessionId>,
) -> Result<ExecutionId, Box<dyn std::error::Error>> {
    let id = ExecutionId::new(name)?;
    let contract = ResultContract::new("clock-proof", NonZeroU32::MIN)?;
    let policy = RetentionPolicy::new(
        contract.clone(),
        ResultTtl::new(120_000)?,
        crate::retained::V5_MAX_BYTES,
    );
    let request = Submission::new(
        session,
        RequestKey::new(name)?,
        Fingerprint::new(name)?,
        id.clone(),
    )
    .with_retention(policy);
    let _ = store.admit(owner, &request).await?;
    let active = store
        .change(owner, &id, Snapshot::admitted().revision(), Change::Start)
        .await?;
    let result = EncodedResult::new(
        contract,
        crate::retained::V5_MAX_BYTES,
        Box::from(b"fixture".as_slice()),
    )?;
    let _ = store
        .change(
            owner,
            &id,
            active.revision(),
            Change::CompleteWithResult(result),
        )
        .await?;
    Ok(id)
}

async fn set_deadline(
    store: &RelationalStore,
    owner: &Owner,
    id: &ExecutionId,
    deadline: u64,
) -> Test {
    let backend = store.db.get_database_backend();
    for sql in [
        "UPDATE executions SET result_expiry=? WHERE principal=? AND scope=? AND execution=?",
        "UPDATE retained_results SET expires_at=? WHERE principal=? AND scope=? AND execution=?",
    ] {
        store
            .db
            .execute_raw(bound(
                backend,
                sql,
                [deadline.to_be_bytes().to_vec().into()]
                    .into_iter()
                    .chain(owner_keys(owner))
                    .chain([identity(id.as_str())]),
            )?)
            .await?;
    }
    Ok(())
}

async fn clear_retained_payload(store: &RelationalStore, owner: &Owner, id: &ExecutionId) -> Test {
    let backend = store.db.get_database_backend();
    for sql in [
        "UPDATE executions SET result_expiry=NULL WHERE principal=? AND scope=? AND execution=?",
        "DELETE FROM retained_results WHERE principal=? AND scope=? AND execution=?",
    ] {
        store
            .db
            .execute_raw(bound(
                backend,
                sql,
                owner_keys(owner).into_iter().chain([identity(id.as_str())]),
            )?)
            .await?;
    }
    Ok(())
}

async fn set_floor(store: &RelationalStore, sample: Option<u64>) -> Test {
    store
        .db
        .execute_raw(bound(
            store.db.get_database_backend(),
            "UPDATE retained_result_quota SET observed_time=? WHERE singleton=1",
            [sample.map(|t| at(t).get().to_be_bytes().to_vec()).into()],
        )?)
        .await?;
    Ok(())
}

async fn floor(store: &RelationalStore) -> ResultOf<Option<UtcMillis>> {
    let row = store
        .db
        .query_one_raw(bound(
            store.db.get_database_backend(),
            "SELECT observed_time FROM retained_result_quota WHERE singleton=1",
            [],
        )?)
        .await
        .map_err(crate::database)?
        .ok_or(StoreError::Corrupt)?;
    epoch(&row, "observed_time")
}

async fn sample(
    store: &RelationalStore,
    owner: &Owner,
    session: Option<&SessionId>,
    id: &ExecutionId,
    sample: u64,
) -> ResultOf<RetainedStatus> {
    store
        .read_result(owner, session, id, move || Ok(at(sample)))
        .await
}

const fn at(value: u64) -> UtcMillis {
    // Shift the synthetic timeline above the admitted TTL; preserve deltas.
    UtcMillis::from_unix_millis(120_000_u64.saturating_add(value))
}
