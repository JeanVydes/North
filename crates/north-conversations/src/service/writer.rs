//! Backend-independent logical writer ownership.

use crate::error::StoreError;
use std::any::Any;
use std::sync::Arc;

/// Private identity of one adapted store instance.
///
/// Writer handles are tied to the instance that issued them; a handle from
/// another instance is rejected before any backend operation.
pub(super) struct StoreIdentity {
    _private: (),
}

impl StoreIdentity {
    pub(super) fn new() -> Self {
        Self { _private: () }
    }
}

/// Fallible release of one erased backend writer.
pub(super) trait ReleaseWriter: Send + Sync {
    fn release(&self, writer: Box<dyn Any + Send>) -> Result<(), StoreError>;
}

/// Owned writer of one conversation, independent of the backend type.
///
/// It represents actual acquired ownership, is not clonable and holds no
/// public backend handle. Explicit release returns the backend's result.
/// Dropping an unreleased handle still invokes the same backend release path
/// as a safety net, so no ownership path can retain the writer indefinitely;
/// the error of that implicit release cannot be reported to a caller.
pub struct ConversationWriter {
    pub(super) owner: Arc<StoreIdentity>,
    pub(super) writer: Option<Box<dyn Any + Send>>,
    release: Arc<dyn ReleaseWriter>,
}

impl ConversationWriter {
    pub(super) fn new(
        owner: Arc<StoreIdentity>,
        writer: Box<dyn Any + Send>,
        release: Arc<dyn ReleaseWriter>,
    ) -> Self {
        Self {
            owner,
            writer: Some(writer),
            release,
        }
    }

    /// Releases the backend writer and returns its result.
    pub(super) fn release(mut self) -> Result<(), StoreError> {
        let writer = self.writer.take().ok_or(StoreError::InvalidWriter)?;
        self.release.release(writer)
    }
}

impl Drop for ConversationWriter {
    fn drop(&mut self) {
        if let Some(writer) = self.writer.take()
            && let Err(error) = self.release.release(writer)
        {
            eprintln!("north: conversation writer release failed: {error}");
        }
    }
}

/// Releases an explicitly held writer while preserving the operation result.
///
/// A committed receipt or an earlier failure is authoritative. A failure of
/// this secondary release is reported to the daemon diagnostic stream rather
/// than replacing the primary result or triggering a retry of committed work.
/// The [`ConversationWriter`] drop path also invokes the backend release path
/// so an unexpected drop cannot retain the writer indefinitely.
///
/// # Errors
/// Returns the primary error, if any. A release failure alone is diagnosed
/// and never replaces a successful primary result.
pub fn release_after<T>(
    store: &dyn crate::ConversationStore<Writer = ConversationWriter>,
    writer: ConversationWriter,
    primary: Result<T, StoreError>,
) -> Result<T, StoreError> {
    match store.release_writer(writer) {
        Ok(()) => primary,
        Err(error) => {
            eprintln!("north: conversation writer release failed: {error}");
            primary
        }
    }
}
