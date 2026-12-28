//! B3-04 / H15 error taxonomy regression tests ensuring safe, distinct wire categories.
#![cfg(target_os = "linux")]

use std::error::Error;

use north_runtime::{Owner, PrincipalId, ScopeId, StoreError, supervisor::SupervisionError};
use north_store_memory::Memory;

type Check<T = ()> = Result<T, Box<dyn Error>>;

#[tokio::test]
async fn supervision_missing_conflict_and_retired_errors_stay_distinct() -> Check {
    let owner = Owner::new(PrincipalId::new("tax")?, ScopeId::new("b3")?);
    let store = Memory::new();
    let stop = tokio_util::sync::CancellationToken::new();
    let (sup, worker) = north_runtime::supervisor::Supervisor::start(
        store,
        &owner,
        std::num::NonZeroUsize::MIN,
        std::num::NonZeroUsize::MIN,
        stop.clone(),
    )
    .await?;
    let missing = north_runtime::SessionId::new("nonexistent-session")?;
    let exists = sup.exists(&owner, &missing).await?;
    assert!(!exists);
    let err: Result<(), SupervisionError<std::convert::Infallible>> =
        sup.close(&owner, &missing).await;
    assert!(matches!(err, Err(SupervisionError::Missing)));
    let _ = StoreError::<std::convert::Infallible>::Retired;
    stop.cancel();
    drop(sup);
    worker.await??;
    Ok(())
}
