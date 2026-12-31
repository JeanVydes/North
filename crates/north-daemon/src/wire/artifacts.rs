//! Bounded, principal- and session-scoped RAEP `ContentTransfer` service.

mod blob;
#[cfg(test)]
mod tests;
mod transfer;

use north_domain::{ArtifactId, TRANSFER_RESOURCE_PREFIX};
use raep_ports::RuntimeError;
use raep_types::{Principal, ResourceId, SessionId};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

/// Default ceiling for one uploaded artifact (16 MiB).
pub(crate) const DEFAULT_MAX_ARTIFACT_BYTES: usize = 16 * 1024 * 1024;
/// Default ceiling for total retained artifact + staging bytes (64 MiB).
pub(crate) const DEFAULT_MAX_TOTAL_BYTES: usize = 64 * 1024 * 1024;
/// Default maximum concurrent in-flight uploads across the daemon.
pub(crate) const DEFAULT_MAX_IN_FLIGHT: usize = 32;
/// Default maximum finalized blobs retained simultaneously.
pub(crate) const DEFAULT_MAX_BLOBS: usize = 128;

#[derive(Clone, Debug)]
pub(crate) struct ArtifactLimits {
    pub(crate) artifact_bytes: usize,
    pub(crate) total_bytes: usize,
    pub(crate) in_flight: usize,
    pub(crate) blobs: usize,
}

impl Default for ArtifactLimits {
    fn default() -> Self {
        Self {
            artifact_bytes: DEFAULT_MAX_ARTIFACT_BYTES,
            total_bytes: DEFAULT_MAX_TOTAL_BYTES,
            in_flight: DEFAULT_MAX_IN_FLIGHT,
            blobs: DEFAULT_MAX_BLOBS,
        }
    }
}

pub(super) struct StagingUpload {
    pub(super) principal: Principal,
    pub(super) session: SessionId,
    pub(super) bytes: Vec<u8>,
}

pub(super) struct StoredBlob {
    pub(super) owners: BTreeMap<Principal, BTreeSet<SessionId>>,
    pub(super) host_pinned: bool,
    pub(super) bytes: Vec<u8>,
}

#[derive(Default)]
pub(super) struct ArtifactTables {
    pub(super) staging: BTreeMap<String, StagingUpload>,
    pub(super) blobs: BTreeMap<norte::BlobId, StoredBlob>,
    pub(super) total_bytes: usize,
}

/// Shared bounded artifact transfer service and content-addressed [`norte::BlobStore`].
#[derive(Clone)]
pub(crate) struct ArtifactStore {
    pub(super) limits: ArtifactLimits,
    pub(super) state: Arc<Mutex<ArtifactTables>>,
}

impl Default for ArtifactStore {
    fn default() -> Self {
        Self::new(ArtifactLimits::default())
    }
}

impl ArtifactStore {
    pub(crate) fn new(limits: ArtifactLimits) -> Self {
        Self {
            limits,
            state: Arc::new(Mutex::new(ArtifactTables::default())),
        }
    }

    pub(super) fn guard(&self) -> std::sync::MutexGuard<'_, ArtifactTables> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Checks whether `resource` is an owned `north.artifact` staging or blob id
    /// bound to `(principal, session)`.
    pub(crate) fn belongs_to(
        &self,
        principal: &Principal,
        session: &SessionId,
        resource: &ResourceId,
    ) -> bool {
        let tables = self.guard();
        if let Some(id) = resource.as_str().strip_prefix(TRANSFER_RESOURCE_PREFIX) {
            return tables
                .staging
                .get(id)
                .is_some_and(|entry| &entry.principal == principal && &entry.session == session);
        }
        if let Ok(artifact) = ArtifactId::from_resource_id(resource) {
            return tables.blobs.get(&artifact.blob_id()).is_some_and(|blob| {
                blob.owners
                    .get(principal)
                    .is_some_and(|sessions| sessions.contains(session))
            });
        }
        false
    }
}

pub(super) fn failed(message: &str, retryable: bool) -> RuntimeError {
    RuntimeError::Failed {
        message: message.to_owned(),
        retryable,
    }
}
