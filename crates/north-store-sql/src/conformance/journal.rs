//! Disposable-engine checks supplementing the official RAEP port suite.
use super::Test;
use raep_ports::{DurableSessionJournal, DurableStorageError};

use north_runtime::{Owner, PrincipalId, ScopeId};

pub(super) async fn verify(store: &crate::RelationalStore) -> Test {
    let owner = Owner::new(PrincipalId::new("principal")?, ScopeId::new("scope")?);
    let journal = store.journal(&owner);
    let resource = "scoped";
    let first = journal.acquire(resource, "host", 120_000).await?;
    let stream = journal
        .recover(resource, 1, 4096, 1, first.fencing_token)
        .await?
        .stream;
    for (principal, scope) in [("other", "scope"), ("principal", "other")] {
        let other = Owner::new(PrincipalId::new(principal)?, ScopeId::new(scope)?);
        let separate = store.journal(&other);
        let lease = separate.acquire(resource, "host", 120_000).await?;
        assert!(matches!(
            separate
                .recover(resource, 1, 4096, 1, first.fencing_token)
                .await,
            Err(DurableStorageError::StaleOwner { .. })
        ));
        let fresh = separate
            .recover(resource, 1, 4096, 1, lease.fencing_token)
            .await?;
        assert_ne!(fresh.stream, stream);
        separate.remove(resource, lease.fencing_token).await?;
        separate.release(&lease).await?;
    }
    assert_eq!(
        journal
            .recover(resource, 1, 4096, 1, first.fencing_token)
            .await?
            .stream,
        stream
    );
    journal.remove(resource, first.fencing_token).await?;
    journal.release(&first).await?;
    retired(&journal).await?;
    headroom(&journal).await?;
    capacity(&journal).await
}

async fn retired(journal: &dyn DurableSessionJournal) -> Test {
    raep_conformance::storage::run_storage_conformance(journal, "north").await?;
    let resource = "retired";
    let first = journal.acquire(resource, "host", 120_000).await?;
    let stream = journal
        .recover(resource, 1, 4096, 1, first.fencing_token)
        .await?
        .stream;
    journal.remove(resource, first.fencing_token).await?;
    journal.release(&first).await?;
    // A late release must not recreate the retired slot.
    journal.release(&first).await?;
    let next = journal.acquire(resource, "host", 120_000).await?;
    assert!(next.fencing_token > first.fencing_token);
    journal.release(&first).await?;
    assert!(matches!(
        journal
            .recover(resource, 1, 4096, 1, first.fencing_token)
            .await,
        Err(DurableStorageError::StaleOwner { .. })
    ));
    let state = journal
        .recover(resource, 1, 4096, 1, next.fencing_token)
        .await?;
    assert_ne!(state.stream, stream);
    assert_eq!(state.high_water, 0);
    journal.remove(resource, next.fencing_token).await?;
    journal.release(&next).await?;
    Ok(())
}

async fn capacity(journal: &dyn DurableSessionJournal) -> Test {
    let mut leases = Vec::new();
    for n in 0..32 {
        leases.push(
            journal
                .acquire(&format!("slot-{n}"), "host", 120_000)
                .await?,
        );
    }
    assert!(matches!(
        journal.acquire("overflow", "host", 120_000).await,
        Err(DurableStorageError::Capacity { max: 32 })
    ));
    let last = leases.pop().ok_or("missing lease")?;
    let renewed = journal.acquire(&last.resource, "host", 120_000).await?;
    assert_eq!(renewed.fencing_token, last.fencing_token);
    journal.remove(&last.resource, last.fencing_token).await?;
    journal.release(&last).await?;
    leases.push(journal.acquire("overflow", "host", 120_000).await?);
    for lease in leases {
        journal.remove(&lease.resource, lease.fencing_token).await?;
        journal.release(&lease).await?;
    }
    Ok(())
}

async fn headroom(journal: &dyn DurableSessionJournal) -> Test {
    use raep_core::{Fingerprint, OperationKey};
    use raep_ports::{DurableAdmission, OperationIntent, OperationReservation};
    use raep_types::{
        ErrorCode, InvocationId, Principal, ProtocolError, ResourceRef, Response, SessionId,
        StandardErrorCode, SubjectId,
    };
    let session = SessionId::generate();
    let owner = "\0".repeat(4096);
    let lease = journal.acquire(session.as_str(), &owner, 120_000).await?;
    let reserve = || OperationReservation {
        allow_effect: true,
        session: session.clone(),
        key: OperationKey::new(
            Principal {
                subject: SubjectId::generate(),
                tenant: None,
            },
            ResourceRef::Session(session.clone()),
            InvocationId::generate(),
        ),
        fingerprint: Fingerprint::new([1; 32]),
        now_millis: 1,
        retention_millis: 86_400_000,
        intent: OperationIntent::Command,
        retry_with_stable_key: false,
    };
    let token = lease.fencing_token;
    let admitted = [reserve(), reserve(), reserve()];
    for request in &admitted {
        assert_eq!(
            journal.reserve_operation(request, token).await?,
            DurableAdmission::Fresh
        );
    }
    let fourth = reserve();
    assert!(matches!(
        journal.reserve_operation(&fourth, token).await,
        Err(DurableStorageError::Capacity { .. })
    ));
    let renewed = journal.acquire(session.as_str(), &owner, 120_000).await?;
    assert_eq!(renewed.fencing_token, token);
    let response = Response::Rejected(ProtocolError {
        code: ErrorCode::Standard(StandardErrorCode::Conflict),
        message: "x".repeat(1_044_480),
        replay_gap: None,
    });
    for request in &admitted {
        journal
            .settle_operation(
                &session,
                &request.key,
                &request.fingerprint,
                &response,
                2,
                token,
            )
            .await?;
    }
    for request in &admitted {
        let DurableAdmission::Replayed { outcome } =
            journal.reserve_operation(request, token).await?
        else {
            return Err("lost retained receipt".into());
        };
        assert_eq!(*outcome, response);
    }
    journal.remove(session.as_str(), token).await?;
    journal.release(&renewed).await?;
    Ok(())
}
