//! Canonical encoding identity at the persisted result boundary.
use super::*;

#[tokio::test]
async fn receipt_and_result_reject_noncanonical_persisted_encoding() -> Test {
    let (_directory, db) = database(false).await?;
    let store = RelationalStore { db, epoch: None };
    let owner = Owner::new(PrincipalId::new("encoding")?, ScopeId::new("scope")?);
    let id = ExecutionId::new("versioned-result")?;
    let contract = ResultContract::new("rollback", std::num::NonZeroU32::MIN)?;
    let work = Submission::new(
        None,
        RequestKey::new(id.as_str())?,
        Fingerprint::new(id.as_str())?,
        id.clone(),
    )
    .with_retention(RetentionPolicy::new(
        contract,
        ResultTtl::new(86_400_000)?,
        crate::retained::V5_MAX_BYTES,
    ));
    let _ = store.admit(&owner, &work).await?;
    let active = store
        .change(&owner, &id, Snapshot::admitted().revision(), Change::Start)
        .await?;
    let _ = store
        .change(
            &owner,
            &id,
            active.revision(),
            Change::CompleteWithResult(result()?),
        )
        .await?;
    // Inspect exact bytes before corrupting the fixture metadata.
    let row = store
        .db
        .query_one_raw(crate::bound(
            sea_orm::DatabaseBackend::Sqlite,
            "SELECT result_contract FROM executions",
            [],
        )?)
        .await?
        .ok_or("result encoding missing")?;
    assert_eq!(
        row.try_get::<Vec<u8>>("", "result_contract")?,
        b"rollback:1"
    );
    for malformed in [
        b"rollback:01".as_slice(),
        b"rollback:0",
        b"rollback:+1",
        b"rollback",
        b"rollback:4294967296",
        b"rollback:1:1",
        b"\xff:1",
    ] {
        store
            .db
            .execute_raw(crate::bound(
                sea_orm::DatabaseBackend::Sqlite,
                "UPDATE executions SET result_contract=?",
                [malformed.to_vec().into()],
            )?)
            .await?;
        assert!(matches!(
            store.receipt(&owner, &work).await,
            Err(StoreError::Corrupt)
        ));
        assert!(matches!(
            store.read_retained(&owner, None, &id).await,
            Err(StoreError::Corrupt)
        ));
        assert!(matches!(
            store.admit(&owner, &work).await,
            Err(StoreError::Corrupt)
        ));
    }
    Ok(())
}
