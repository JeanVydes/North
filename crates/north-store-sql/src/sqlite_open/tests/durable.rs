use super::{Fingerprint, Owner, PrincipalId, RequestKey, ScopeId, SessionId, Store, Test, run};

// A failed 33rd create cannot leave a host row. Existing identities remain
// usable after the original sealed pool has closed and the store reopens.
pub(super) async fn durable_capacity(path: std::path::PathBuf) -> Test {
    use north_runtime::StoreError;
    use raep_ports::DurableSessionJournal;
    use sea_orm::ConnectionTrait as _;
    type Check = Result<(), Box<dyn std::error::Error + Send + Sync>>;
    let owner = Owner::new(PrincipalId::new("protocol")?, ScopeId::new("capacity")?);
    let original = owner.clone();
    run(path.clone(), move |store| fill(store, original))
        .await?
        .map_err(|e| e.to_string())?;
    let reopened: Check = run(path, move |store| async move {
        assert!(matches!(
            store.verify_journal_mode(false).await,
            Err(StoreError::Conflict)
        ));
        let (store, journal) = store.with_journal(&owner).await?;
        let extra = SessionId::new("overflow")?;
        assert!(!store.exists(&owner, &extra).await?);
        let id = store
            .create(
                &owner,
                &RequestKey::new("key-0")?,
                &Fingerprint::new("fresh")?,
                &extra,
            )
            .await?;
        assert_eq!(id.as_str(), "id-0");
        let lease = journal.acquire(id.as_str(), "host", 120_000).await?;
        let state = journal
            .recover(id.as_str(), 1, 4096, 1, lease.fencing_token)
            .await?;
        assert_eq!(state.high_water, 0);
        close_and_settle(&store, &journal, &owner, &id, lease.fencing_token).await?;
        // Close keeps the original fence until its receipt can settle, but
        // does not permit a fresh attach for the retired session.
        assert!(journal.acquire(id.as_str(), "host", 120_000).await.is_err());
        assert_eq!(
            journal
                .recover(id.as_str(), 1, 4096, 1, lease.fencing_token)
                .await?
                .stream,
            state.stream
        );
        assert_eq!(
            store
                .create(
                    &owner,
                    &RequestKey::new("overflow")?,
                    &Fingerprint::new("fresh")?,
                    &extra
                )
                .await?,
            extra
        );
        // Advance only the test's retention marker; no sleeping to exercise
        // reclamation, and no production clock override.
        store
            .db
            .execute_unprepared(
                "UPDATE raep_sessions SET retire_after=0 WHERE retire_after IS NOT NULL",
            )
            .await?;
        verify_uncertain(&store, &journal, &owner).await?;
        let replacement = SessionId::new("replacement")?;
        store.close(&owner, &extra).await?;
        store
            .create(
                &owner,
                &RequestKey::new("replacement")?,
                &Fingerprint::new("fresh")?,
                &replacement,
            )
            .await?;
        assert!(matches!(
            journal
                .recover(id.as_str(), 1, 4096, 1, lease.fencing_token)
                .await,
            Err(raep_ports::DurableStorageError::StaleOwner { .. })
        ));
        Ok(())
    })
    .await?;
    reopened.map_err(|e| e.to_string())?;
    Ok(())
}

async fn fill(
    store: crate::RelationalStore,
    original: Owner,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use north_runtime::StoreError;
    let (store, _journal) = store.with_journal(&original).await?;
    let fp = Fingerprint::new("fresh")?;
    for i in 0..32 {
        let id = SessionId::new(format!("id-{i}"))?;
        let key = RequestKey::new(format!("key-{i}"))?;
        assert_eq!(store.create(&original, &key, &fp, &id).await?, id);
    }
    let extra = SessionId::new("overflow")?;
    assert!(matches!(
        store
            .create(&original, &RequestKey::new("overflow")?, &fp, &extra)
            .await,
        Err(StoreError::Limit)
    ));
    Ok(())
}

async fn close_and_settle(
    store: &crate::RelationalStore,
    journal: &dyn raep_ports::DurableSessionJournal,
    owner: &Owner,
    id: &SessionId,
    token: u64,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let reservation = reserve_close(id)?;
    assert!(matches!(
        journal.reserve_operation(&reservation, token).await?,
        raep_ports::DurableAdmission::Fresh
    ));
    assert!(journal.remove(id.as_str(), token).await.is_err());
    store.close(owner, id).await?;
    journal
        .settle_operation(
            &reservation.session,
            &reservation.key,
            &reservation.fingerprint,
            &raep_types::Response::Closed(reservation.session.clone()),
            2,
            token,
        )
        .await?;
    Ok(())
}

fn reserve_close(
    id: &SessionId,
) -> Result<raep_ports::OperationReservation, Box<dyn std::error::Error + Send + Sync>> {
    use raep_types::{InvocationId, Principal, ResourceRef, SubjectId};
    let session = raep_types::SessionId::new(id.as_str())?;
    Ok(raep_ports::OperationReservation {
        key: raep_core::OperationKey::new(
            Principal {
                subject: SubjectId::generate(),
                tenant: None,
            },
            ResourceRef::Session(session.clone()),
            InvocationId::generate(),
        ),
        session,
        fingerprint: raep_core::Fingerprint::new([1; 32]),
        allow_effect: true,
        now_millis: 1,
        retention_millis: 86_400_000,
        intent: raep_ports::OperationIntent::Command,
        retry_with_stable_key: false,
    })
}

async fn verify_uncertain(
    store: &crate::RelationalStore,
    journal: &dyn raep_ports::DurableSessionJournal,
    owner: &Owner,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let id = SessionId::new("id-1")?;
    let lease = journal.acquire(id.as_str(), "host", 120_000).await?;
    let reservation = reserve_close(&id)?;
    assert!(matches!(
        journal
            .reserve_operation(&reservation, lease.fencing_token)
            .await?,
        raep_ports::DurableAdmission::Fresh
    ));
    journal
        .mark_operation_indeterminate(
            &reservation.session,
            &reservation.key,
            &reservation.fingerprint,
            lease.fencing_token,
        )
        .await?;
    assert!(matches!(
        store.close(owner, &id).await,
        Err(north_runtime::StoreError::Conflict)
    ));
    assert!(
        journal
            .remove(id.as_str(), lease.fencing_token)
            .await
            .is_err()
    );
    assert!(matches!(
        journal
            .reserve_operation(&reservation, lease.fencing_token)
            .await?,
        raep_ports::DurableAdmission::Indeterminate
    ));
    Ok(())
}
