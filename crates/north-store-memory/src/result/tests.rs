use super::*;
use north_runtime::{
    Admission, EncodedResult, Fingerprint, PrincipalId, RequestKey, ResultContract, ResultTtl,
    Revision, ScopeId, Store, Submission,
};

#[tokio::test]
async fn observed_expiry_is_irreversible_and_reclaim_preserves_the_receipt()
-> Result<(), Box<dyn std::error::Error>> {
    let store = Memory::new();
    let owner = Owner::new(PrincipalId::new("owner")?, ScopeId::new("scope")?);
    let id = ExecutionId::new("earlier")?;
    let policy = RetentionPolicy::new(
        ResultContract::new("encoding", std::num::NonZeroU32::MIN)?,
        ResultTtl::new(60_000)?,
        std::num::NonZeroUsize::MIN.saturating_add(16_383),
    );
    let request = Submission::new(
        None,
        RequestKey::new("key")?,
        Fingerprint::new("intent")?,
        id.clone(),
    )
    .with_retention(policy.clone());
    assert_eq!(
        store.admit(&owner, &request).await?,
        Admission::Fresh(id.clone())
    );
    let active = store
        .change(&owner, &id, Revision::new(0), Change::Start)
        .await?;
    let encoded = EncodedResult::new(
        policy.contract().clone(),
        std::num::NonZeroUsize::MIN.saturating_add(16_383),
        Box::new([1]),
    )?;
    store
        .change(
            &owner,
            &id,
            active.revision(),
            Change::CompleteWithResult(encoded),
        )
        .await?;

    {
        let mut table = lock(&store.state)?;
        let RetainedStatus::Ready(value) = table.read_result(&owner, None, &id, read_clock)? else {
            return Err("missing active retention".into());
        };
        let before_floor = UtcMillis::from_unix_millis(0);
        let try_rollback = || Ok(before_floor);
        assert!(matches!(
            table.read_result(&owner, None, &id, try_rollback),
            Err(StoreError::ClockRollback)
        ));
        let expiry = value.expires_at();
        assert_eq!(
            table.read_result(&owner, None, &id, || Ok(expiry))?,
            RetainedStatus::Expired
        );
        assert_eq!(
            table.read_result(&owner, None, &id, try_rollback)?,
            RetainedStatus::Expired
        );
        table.reserve_at(&owner, expiry)?;
        assert!(
            table
                .executions
                .iter()
                .any(|record| matches!(record.result, Slot::Expired(_)))
        );
    }
    assert_eq!(
        store.read_retained(&owner, None, &id).await?,
        RetainedStatus::Expired
    );
    assert_eq!(store.admit(&owner, &request).await?, Admission::Replay(id));
    Ok(())
}

fn seeded(
    owner: &Owner,
    name: &str,
    session: Option<SessionId>,
    deadline: u64,
) -> Result<Record, Box<dyn std::error::Error>> {
    let contract = ResultContract::new("encoding", std::num::NonZeroU32::MIN)?;
    let ttl = ResultTtl::new(deadline.checked_sub(50).ok_or("invalid fixture deadline")?)?;
    let (active, _) = north_runtime::Snapshot::admitted().advance(Change::Start)?;
    let (value, _) = active.advance(Change::Settle(Outcome::Completed))?;
    Ok(Record {
        owner: owner.clone(),
        id: ExecutionId::new(name)?,
        session,
        key: RequestKey::new(name)?,
        fingerprint: Fingerprint::new("result")?,
        value,
        events: Vec::new(),
        native_bytes: 0,
        native_count: 0,
        retention: Some(RetentionPolicy::new(
            contract.clone(),
            ttl,
            std::num::NonZeroUsize::MIN.saturating_add(16_383),
        )),
        result: Slot::Ready(RetainedValue::new(
            EncodedResult::new(
                contract,
                std::num::NonZeroUsize::MIN.saturating_add(16_383),
                Box::new([42]),
            )?,
            UtcMillis::from_unix_millis(deadline),
        )),
    })
}

#[test]
fn one_expiry_observation_proves_older_deadlines_after_a_clock_rollback()
-> Result<(), Box<dyn std::error::Error>> {
    let owner = Owner::new(PrincipalId::new("owner")?, ScopeId::new("scope")?);
    let closed = SessionId::new("closed")?;
    let mut table = Tables {
        executions: vec![
            seeded(&owner, "a", None, 100)?,
            seeded(&owner, "b", None, 150)?,
            seeded(&owner, "c", None, 300)?,
            seeded(&owner, "closed", Some(closed.clone()), 120)?,
        ],
        sessions: vec![super::super::Session {
            owner: owner.clone(),
            id: closed.clone(),
            key: RequestKey::new("closed")?,
            fingerprint: Fingerprint::new("session")?,
            open: false,
        }],
        result_floor: Some(UtcMillis::from_unix_millis(50)),
    };
    assert_scope_rejections_leave_floor(&mut table, &owner, &closed)?;
    let read_at = || Ok(UtcMillis::from_unix_millis(200));
    assert_eq!(
        table.read_result(&owner, None, &ExecutionId::new("a")?, read_at)?,
        RetainedStatus::Expired
    );
    assert_eq!(table.result_floor, Some(UtcMillis::from_unix_millis(200)));
    let rollback = || Ok(UtcMillis::from_unix_millis(125));
    assert_eq!(
        table.read_result(&owner, None, &ExecutionId::new("b")?, rollback)?,
        RetainedStatus::Expired
    );
    assert!(matches!(
        table.read_result(&owner, None, &ExecutionId::new("c")?, rollback),
        Err(StoreError::ClockRollback)
    ));
    Ok(())
}

fn assert_scope_rejections_leave_floor(
    table: &mut Tables,
    owner: &Owner,
    closed: &SessionId,
) -> Result<(), Box<dyn std::error::Error>> {
    let outsider = Owner::new(PrincipalId::new("foreign")?, owner.scope().clone());
    let fake = SessionId::new("stale")?;
    let clock_calls = std::cell::Cell::new(0);
    let clock = || {
        clock_calls.set(1);
        Ok(UtcMillis::from_unix_millis(500))
    };
    for (caller, session, id) in [
        (&outsider, None, ExecutionId::new("a")?),
        (owner, Some(closed), ExecutionId::new("closed")?),
        (owner, Some(&fake), ExecutionId::new("a")?),
    ] {
        assert!(matches!(
            table.read_result(caller, session, &id, clock),
            Err(StoreError::Missing)
        ));
    }
    assert_eq!(clock_calls.get(), 0);
    assert_eq!(table.result_floor, Some(UtcMillis::from_unix_millis(50)));
    Ok(())
}

#[test]
fn invalid_record_shape_cannot_masquerade_as_absence_or_expiry()
-> Result<(), Box<dyn std::error::Error>> {
    let owner = Owner::new(PrincipalId::new("owner")?, ScopeId::new("scope")?);
    let id = ExecutionId::new("result")?;
    let mut missing = seeded(&owner, "result", None, 100)?;
    missing.result = Slot::Empty;
    let mut table = Tables {
        executions: vec![missing],
        result_floor: Some(UtcMillis::from_unix_millis(50)),
        ..Tables::default()
    };
    assert_corrupt(&mut table, &owner, &id);
    let record = table.executions.first_mut().ok_or("missing fixture")?;
    record.result = Slot::Expired(UtcMillis::from_unix_millis(100));
    assert_corrupt(&mut table, &owner, &id);
    let record = table.executions.first_mut().ok_or("missing fixture")?;
    record.result = Slot::Empty;
    record.retention = None;
    assert_eq!(
        table.read_result(&owner, None, &id, read_clock)?,
        RetainedStatus::Absent
    );

    let record = table.executions.first_mut().ok_or("missing fixture")?;
    let contract = ResultContract::new("encoding", std::num::NonZeroU32::MIN)?;
    record.retention = Some(RetentionPolicy::new(
        contract,
        ResultTtl::new(50)?,
        std::num::NonZeroUsize::MIN.saturating_add(16_383),
    ));
    record.value = north_runtime::Snapshot::admitted();
    assert_corrupt(&mut table, &owner, &id);
    let record = table.executions.first_mut().ok_or("missing fixture")?;
    record.result = Slot::Reserved;
    assert_eq!(
        table.read_result(&owner, None, &id, read_clock)?,
        RetainedStatus::Pending
    );
    let record = table.executions.first_mut().ok_or("missing fixture")?;
    record.value = record.value.advance(Change::Recover)?.0;
    assert_corrupt(&mut table, &owner, &id);
    let record = table.executions.first_mut().ok_or("missing fixture")?;
    record.result = Slot::Empty;
    assert_eq!(
        table.read_result(&owner, None, &id, read_clock)?,
        RetainedStatus::Absent
    );
    Ok(())
}

fn assert_corrupt(table: &mut Tables, owner: &Owner, id: &ExecutionId) {
    let caller_clock = || Err(StoreError::ClockUnavailable);
    assert!(matches!(
        table.read_result(owner, None, id, caller_clock),
        Err(StoreError::Corrupt)
    ));
    assert_eq!(table.result_floor, Some(UtcMillis::from_unix_millis(50)));
}

#[test]
fn expiry_shorter_than_policy_is_corrupt_even_below_floor() -> Result<(), Box<dyn std::error::Error>>
{
    let owner = Owner::new(PrincipalId::new("owner")?, ScopeId::new("scope")?);
    let id = ExecutionId::new("result")?;
    let mut record = seeded(&owner, "result", None, 100)?;
    let encoded = EncodedResult::new(
        record
            .retention
            .as_ref()
            .ok_or("missing policy")?
            .contract()
            .clone(),
        std::num::NonZeroUsize::MIN.saturating_add(16_383),
        Box::new([42]),
    )?;
    let expiry = UtcMillis::from_unix_millis(49);
    for slot in [
        Slot::Ready(RetainedValue::new(encoded, expiry)),
        Slot::Expired(expiry),
    ] {
        record.result = slot;
        let mut tables = Tables {
            executions: vec![record],
            ..Tables::default()
        };
        for value in [10, 100] {
            let floor = Some(UtcMillis::from_unix_millis(value));
            tables.result_floor = floor;
            assert!(matches!(
                tables.read_result(&owner, None, &id, || Err(StoreError::ClockUnavailable)),
                Err(StoreError::Corrupt)
            ));
            assert_eq!(tables.result_floor, floor);
        }
        record = tables.executions.pop().ok_or("missing execution fixture")?;
    }
    Ok(())
}
