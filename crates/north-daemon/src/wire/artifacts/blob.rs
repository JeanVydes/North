//! `BlobStore` and verified `ResourceAccess::resolve` projection for [`ArtifactStore`].

use super::{ArtifactStore, StoredBlob};
use async_trait::async_trait;
use norte::{BlobId, BlobStore, MediaKind, MediaPart, MediaSource, MimeType, Part};
use north_domain::{ArtifactId, parse_release_resource_id, session_release_tag};
use raep_ports::RuntimeError;
use raep_types::{Principal, ResourceId};
use std::collections::BTreeMap;

impl ArtifactStore {
    /// Resolves a finalized `north.artifact` blob into a verified [`Part::Media`]
    /// for its authorized principal.
    ///
    /// # Errors
    /// Returns [`RuntimeError::NotFound`] or integrity failure on mismatch.
    pub(crate) fn resolve_part(
        &self,
        principal: &Principal,
        resource: &ResourceId,
    ) -> Result<Part, RuntimeError> {
        let artifact =
            ArtifactId::from_resource_id(resource).map_err(|_| RuntimeError::NotFound)?;
        let bytes = {
            let tables = self.guard();
            let blob = tables
                .blobs
                .get(&artifact.blob_id())
                .filter(|blob| blob.owners.contains_key(principal))
                .ok_or(RuntimeError::NotFound)?;
            blob.bytes.clone()
        };
        if BlobId::of(&bytes) != artifact.blob_id() {
            return Err(RuntimeError::Failed {
                message: "artifact integrity check failed".to_owned(),
                retryable: false,
            });
        }
        let mime = MimeType::new("application/octet-stream").map_err(|_| RuntimeError::Failed {
            message: "invalid fallback mime".to_owned(),
            retryable: false,
        })?;
        Ok(Part::Media(MediaPart::new(
            MediaKind::Document,
            MediaSource::Inline(bytes),
            mime,
        )))
    }

    /// Resolves any [`MediaSource::Blob`] parts in `message` that belong to
    /// `(principal, session)`, verifying content integrity before inlining.
    ///
    /// # Errors
    /// Returns [`RuntimeError::NotFound`] if a blob is absent or unauthorized
    /// for `(principal, session)`, or [`RuntimeError::Failed`] on integrity mismatch.
    pub(crate) fn resolve_message_blobs(
        &self,
        principal: &Principal,
        session: &raep_types::SessionId,
        message: &mut norte::Message,
    ) -> Result<(), RuntimeError> {
        for part in &mut message.parts {
            if let Part::Media(media) = part
                && let MediaSource::Blob(blob_id) = media.source
            {
                let bytes = {
                    let tables = self.guard();
                    let blob = tables
                        .blobs
                        .get(&blob_id)
                        .filter(|entry| {
                            entry
                                .owners
                                .get(principal)
                                .is_some_and(|sessions| sessions.contains(session))
                        })
                        .ok_or(RuntimeError::NotFound)?;
                    blob.bytes.clone()
                };
                if BlobId::of(&bytes) != blob_id {
                    return Err(RuntimeError::Failed {
                        message: "artifact integrity check failed".to_owned(),
                        retryable: false,
                    });
                }
                media.source = MediaSource::Inline(bytes);
            }
        }
        Ok(())
    }

    /// Detaches `(principal, session)` ownership from a validated `rel:<tag>:<blob>` handle.
    pub(super) fn release_by_resource(
        &self,
        principal: &Principal,
        resource_id: &ResourceId,
    ) -> Result<ResourceId, RuntimeError> {
        let (tag, artifact) =
            parse_release_resource_id(resource_id).ok_or(RuntimeError::NotFound)?;
        let target_session = {
            let tables = self.guard();
            tables
                .blobs
                .get(&artifact.blob_id())
                .and_then(|blob| blob.owners.get(principal))
                .and_then(|s| {
                    s.iter()
                        .find(|sid| session_release_tag(sid) == tag)
                        .cloned()
                })
                .ok_or(RuntimeError::NotFound)?
        };
        if !self.release_blob(principal, &target_session, artifact.blob_id()) {
            return Err(RuntimeError::NotFound);
        }
        Ok(resource_id.clone())
    }

    /// Detaches `(principal, session)` ownership from one finalized blob.
    ///
    /// Evicts the underlying bytes only when the blob is neither `host_pinned`
    /// nor still owned by any other `(principal, session)`.
    pub(crate) fn release_blob(
        &self,
        principal: &Principal,
        session: &raep_types::SessionId,
        blob_id: BlobId,
    ) -> bool {
        let mut tables = self.guard();
        let Some((blob_len, evict)) = tables.blobs.get_mut(&blob_id).and_then(|blob| {
            let sessions = blob.owners.get_mut(principal)?;
            if !sessions.remove(session) {
                return None;
            }
            if sessions.is_empty() {
                blob.owners.remove(principal);
            }
            let evict = !blob.host_pinned && blob.owners.is_empty();
            Some((blob.bytes.len(), evict))
        }) else {
            return false;
        };
        let scope = (principal.clone(), session.clone());
        if let Some(usage) = tables.sessions.get_mut(&scope) {
            usage.bytes = usage.bytes.saturating_sub(blob_len);
            usage.blobs = usage.blobs.saturating_sub(1);
        }
        tables.prune_session(&scope);
        if evict {
            let _ = tables.blobs.remove(&blob_id);
            tables.total_bytes = tables.total_bytes.saturating_sub(blob_len);
        }
        true
    }

    /// Drops staging transfers and detaches finalized blobs owned by `(principal, session)`.
    pub(crate) fn release_session(&self, principal: &Principal, session: &raep_types::SessionId) {
        let mut tables = self.guard();
        let mut reclaimed: usize = 0;
        tables.staging.retain(|_, entry| {
            let remove = &entry.principal == principal && &entry.session == session;
            if remove {
                reclaimed = reclaimed.saturating_add(entry.bytes.len());
            }
            !remove
        });
        tables.blobs.retain(|_, blob| {
            if let Some(sessions) = blob.owners.get_mut(principal) {
                sessions.remove(session);
                if sessions.is_empty() {
                    blob.owners.remove(principal);
                }
            }
            if !blob.host_pinned && blob.owners.is_empty() {
                reclaimed = reclaimed.saturating_add(blob.bytes.len());
                return false;
            }
            true
        });
        tables
            .sessions
            .remove(&(principal.clone(), session.clone()));
        tables.total_bytes = tables.total_bytes.saturating_sub(reclaimed);
    }
}

#[async_trait]
impl BlobStore for ArtifactStore {
    async fn put(&self, bytes: &[u8]) -> norte::Result<BlobId> {
        if bytes.is_empty() || bytes.len() > self.limits.artifact_bytes {
            return Err(norte::Error::LimitExceeded {
                what: "artifact blob".to_owned(),
                limit: self.limits.artifact_bytes,
            });
        }
        let id = BlobId::of(bytes);
        let mut tables = self.guard();
        if let Some(existing) = tables.blobs.get_mut(&id) {
            existing.host_pinned = true;
            return Ok(id);
        }
        if tables.blobs.len() >= self.limits.blobs {
            return Err(norte::Error::LimitExceeded {
                what: "artifact blob count".to_owned(),
                limit: self.limits.blobs,
            });
        }
        let next_total = tables
            .total_bytes
            .checked_add(bytes.len())
            .filter(|total| *total <= self.limits.total_bytes)
            .ok_or_else(|| norte::Error::LimitExceeded {
                what: "artifact storage bytes".to_owned(),
                limit: self.limits.total_bytes,
            })?;
        tables.blobs.insert(
            id,
            StoredBlob {
                owners: BTreeMap::new(),
                host_pinned: true,
                bytes: bytes.to_vec(),
            },
        );
        tables.total_bytes = next_total;
        Ok(id)
    }

    async fn get(&self, id: BlobId) -> norte::Result<Vec<u8>> {
        let bytes = {
            let tables = self.guard();
            tables
                .blobs
                .get(&id)
                .map(|blob| blob.bytes.clone())
                .ok_or(norte::Error::BlobNotFound(id))?
        };
        if BlobId::of(&bytes) != id {
            return Err(norte::Error::BlobNotFound(id));
        }
        Ok(bytes)
    }

    async fn contains(&self, id: BlobId) -> norte::Result<bool> {
        Ok(self.guard().blobs.contains_key(&id))
    }
}

#[async_trait]
impl north_operation_api::ArtifactAccess for ArtifactStore {
    async fn read_session_artifact(
        &self,
        principal: &Principal,
        session: &raep_types::SessionId,
        id: ArtifactId,
    ) -> Result<Option<Vec<u8>>, RuntimeError> {
        let blob_id = id.blob_id();
        let bytes = {
            let tables = self.guard();
            tables
                .blobs
                .get(&blob_id)
                .filter(|entry| {
                    entry
                        .owners
                        .get(principal)
                        .is_some_and(|sessions| sessions.contains(session))
                })
                .map(|entry| entry.bytes.clone())
        };
        let Some(bytes) = bytes else {
            return Ok(None);
        };
        if BlobId::of(&bytes) != blob_id {
            return Err(RuntimeError::Failed {
                message: "artifact integrity check failed".to_owned(),
                retryable: false,
            });
        }
        Ok(Some(bytes))
    }
}
