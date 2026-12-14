//! Discriminating regression tests for supervised observation.

use crate::store::SqliteStore;
use north_runtime::{
    Cursor, ExecutionId, Fingerprint, Owner, PrincipalId, RequestKey, ScopeId, Store, Submission,
};
use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{Notify, Semaphore, mpsc};

use super::{Shared, SupervisionError, Supervisor};

#[tokio::test]
async fn a_receipt_without_a_worker_reports_unknown_instead_of_waiting()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let store = SqliteStore::open(&directory.path().join("orphan.sqlite"))?;
    let owner = Owner::new(PrincipalId::new("operator")?, ScopeId::new("owned")?);
    let id = ExecutionId::new("execution")?;
    let candidate = Submission::new(
        None,
        RequestKey::new("request")?,
        Fingerprint::new("fingerprint")?,
        id.clone(),
    );
    let _receipt = store.admit(&owner, &candidate)?;
    let (inbox, _no_driver) = mpsc::channel(1);
    let capacity = NonZeroUsize::MIN;
    let supervisor = Supervisor {
        shared: Arc::new(Shared {
            owner: owner.clone(),
            store,
            changed: Notify::new(),
            active: Mutex::new(std::collections::HashMap::new()),
            capacity: Arc::new(Semaphore::new(capacity.get())),
        }),
        inbox,
    };
    let result = tokio::time::timeout(
        Duration::from_secs(1),
        supervisor.next(&owner, &id, Cursor::new(0)),
    )
    .await?;
    assert!(matches!(result, Err(SupervisionError::Unknown)));
    Ok(())
}

#[tokio::test]
async fn saturation_does_not_take_away_a_known_receipt() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteStore::open(&dir.path().join("receipt.sqlite"))?;
    let owner = Owner::new(PrincipalId::new("operator")?, ScopeId::new("owned")?);
    let id = ExecutionId::new("original")?;
    let candidate = |fingerprint: &str, key: &str| {
        Ok::<_, north_runtime::InvalidInput>(Submission::new(
            None,
            RequestKey::new(key)?,
            Fingerprint::new(fingerprint)?,
            id.clone(),
        ))
    };
    let _receipt = store.admit(&owner, &candidate("same", "request")?)?;
    let (inbox, _no_driver) = mpsc::channel(1);
    let capacity = Arc::new(Semaphore::new(1));
    let _busy = Arc::clone(&capacity).try_acquire_owned()?;
    let supervisor = Supervisor {
        shared: Arc::new(Shared {
            owner: owner.clone(),
            store,
            changed: Notify::new(),
            active: Mutex::new(std::collections::HashMap::new()),
            capacity,
        }),
        inbox,
    };
    let prompt = || north_runtime::Prompt::new("text");
    assert_eq!(
        supervisor
            .submit(&owner, candidate("same", "request")?, prompt()?)
            .await?,
        id
    );
    assert!(matches!(
        supervisor
            .submit(&owner, candidate("changed", "request")?, prompt()?)
            .await,
        Err(SupervisionError::Conflict)
    ));
    assert!(matches!(
        supervisor
            .submit(&owner, candidate("same", "fresh")?, prompt()?)
            .await,
        Err(SupervisionError::Limit)
    ));
    Ok(())
}

#[tokio::test]
async fn stopped_dispatch_never_grants_permission_to_send() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = tempfile::tempdir()?;
    let store = SqliteStore::open(&directory.path().join("cancel.sqlite"))?;
    let owner = Owner::new(PrincipalId::new("operator")?, ScopeId::new("owned")?);
    let id = ExecutionId::new("before-send")?;
    let candidate = Submission::new(
        None,
        RequestKey::new("cancel")?,
        Fingerprint::new("fresh")?,
        id.clone(),
    );
    let _receipt = store.admit(&owner, &candidate)?;
    let supervisor = Arc::new(Shared {
        owner: owner.clone(),
        store,
        changed: Notify::new(),
        active: Mutex::new(std::collections::HashMap::new()),
        capacity: Arc::new(Semaphore::new(1)),
    });
    let stop = tokio_util::sync::CancellationToken::new();
    stop.cancel();
    assert!(!super::execution::begin(&supervisor, &owner, &id, &stop).await?);
    assert_eq!(
        supervisor.store.snapshot(&owner, &id)?.state(),
        north_runtime::State::Terminal(north_runtime::Outcome::Cancelled)
    );
    Ok(())
}
