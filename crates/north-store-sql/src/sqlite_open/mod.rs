//! Explicit Linux-only `SQLite` provisioning and leased service composition.
//!
//! Requires a trusted dedicated service UID, local filesystem with locks and
//! inode xattrs, and a private real directory below non-writable ancestors.
//! Unsupported deployment conditions fail closed; this is not the daemon default.

mod bootstrap;
mod lease;
#[cfg(test)]
#[path = "../../tests/private/sqlite_open.rs"]
mod tests;

use std::{future::Future, path::PathBuf};

use sea_orm::DatabaseConnection;

use crate::RelationalStore;

/// Sanitized errors from opening, provisioning, or draining a `SQLite` store.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    /// The private path, file provenance, or filesystem policy is not valid.
    #[error("SQLite path or provenance rejected")]
    Path,
    /// A different owner already holds the cooperative lease.
    #[error("SQLite recovery lease is held")]
    Held,
    /// The compiled `SQLite` hard limit could not be attested.
    #[error("SQLite build does not meet the native limit policy")]
    Limits,
    /// The file format, sidecars, or database schema are incompatible.
    #[error("SQLite format or sidecar rejected")]
    Format,
    /// `SQLite` did not confirm opening, provisioning, or closing.
    #[error("SQLite operation unavailable")]
    Unavailable,
    /// The composed lifecycle ended unexpectedly.
    #[error("SQLite lifecycle task unavailable")]
    Task,
}

impl From<lease::Denied> for OpenError {
    fn from(error: lease::Denied) -> Self {
        match error {
            lease::Denied::Held => Self::Held,
            lease::Denied::Path => Self::Path,
            lease::Denied::Io => Self::Unavailable,
        }
    }
}

/// Create and seal a fresh private `SQLite` database, never enroll an existing
/// database. A failed provisioning attempt may leave an unsealed file for
/// operators to inspect; no existing database or sidecar is removed.
///
/// The returned future is a completion waiter. Dropping it does not abort
/// provisioning once started. The composition runtime must remain active.
///
/// # Errors
/// Returns a sanitized failure if the lease, native limit, schema, or durable
/// format seal cannot be established.
pub fn provision(path: PathBuf) -> impl Future<Output = Result<(), OpenError>> + Send {
    let worker = spawn_owner(bootstrap::provision(path));
    async { worker?.await.map_err(|_| OpenError::Task)? }
}

/// Run the one composed service lifecycle with a verified, leased `SQLite`
/// store. The owner starts before database I/O, keeps the pool and lease
/// private, and awaits pool closure before release. The service must join
/// all operation owners before returning and must not return the store.
/// Dropping the completion waiter does not abort this owner. Issue stop
/// through the service lifecycle, await completion, and keep Tokio running
/// until drained; forcibly destroying the whole runtime is not a drain.
///
/// # Errors
/// Returns a sanitized opening, leasing, task, or shutdown failure.
pub fn run<T, F>(
    path: PathBuf,
    service: impl FnOnce(RelationalStore) -> F + Send + 'static,
) -> impl Future<Output = Result<T, OpenError>> + Send
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let owner = spawn_owner(async move {
        let (db, lease) = bootstrap::open(path).await?;
        let store = RelationalStore {
            db: db.clone(),
            epoch: None,
        };
        let result = tokio::spawn(async move { service(store).await }).await;
        close(db).await?;
        drop(lease);
        result.map_err(|_| OpenError::Task)
    });
    async { owner?.await.map_err(|_| OpenError::Task)? }
}

fn spawn_owner<T: Send + 'static>(
    job: impl Future<Output = T> + Send + 'static,
) -> Result<tokio::task::JoinHandle<T>, OpenError> {
    let handle = tokio::runtime::Handle::try_current().map_err(|_| OpenError::Task)?;
    Ok(handle.spawn(job))
}

async fn close(db: DatabaseConnection) -> Result<(), OpenError> {
    db.close().await.map_err(|_| OpenError::Unavailable)
}
