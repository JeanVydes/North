//! RAEP `ContentTransfer` implementation for [`ArtifactStore`].

use super::{ArtifactStore, StagingUpload, StoredBlob, failed};
use north_domain::{
    ARTIFACT_EXTENSION_NAME, ArtifactId, NorthDomain, TRANSFER_RESOURCE_PREFIX,
    is_release_resource_id, is_transfer_resource_id,
};
use north_operation_api::{InvocationContext, ResourceRef};
use raep_ports::{ContentTransfer, RuntimeError, RuntimeFuture};
use raep_types::{InvocationId, Principal, ResourceId, SessionId, TransferChunk, TransferRequest};
use std::collections::{BTreeMap, BTreeSet};

impl ArtifactStore {
    pub(super) fn begin(
        &self,
        principal: &Principal,
        session: &SessionId,
        chunk: &[u8],
    ) -> Result<ResourceId, RuntimeError> {
        if chunk.len() > self.limits.artifact_bytes {
            return Err(failed("artifact exceeds maximum size", false));
        }
        let mut tables = self.guard();
        if tables.staging.len() >= self.limits.in_flight {
            return Err(failed("too many concurrent artifact transfers", true));
        }
        let scope = (principal.clone(), session.clone());
        let usage = tables.sessions.get(&scope).copied().unwrap_or_default();
        if usage.in_flight >= self.limits.session_in_flight {
            return Err(failed("session concurrent transfer limit reached", true));
        }
        let next_session_bytes = usage
            .bytes
            .checked_add(chunk.len())
            .filter(|bytes| *bytes <= self.limits.session_bytes)
            .ok_or_else(|| failed("session artifact capacity exhausted", true))?;
        let next_total = tables
            .total_bytes
            .checked_add(chunk.len())
            .filter(|total| *total <= self.limits.total_bytes)
            .ok_or_else(|| failed("artifact storage capacity exhausted", true))?;
        let token = InvocationId::generate().to_string();
        let resource_id = ResourceId::new(format!("{TRANSFER_RESOURCE_PREFIX}{token}"))
            .map_err(|_| RuntimeError::InvalidIdentifier)?;
        tables.staging.insert(
            token,
            StagingUpload {
                principal: principal.clone(),
                session: session.clone(),
                bytes: chunk.to_vec(),
            },
        );
        let entry = tables.sessions.entry(scope).or_default();
        entry.bytes = next_session_bytes;
        entry.in_flight = entry.in_flight.saturating_add(1);
        tables.total_bytes = next_total;
        Ok(resource_id)
    }

    fn append(
        &self,
        principal: &Principal,
        resource_id: &ResourceId,
        offset: u64,
        chunk: &[u8],
    ) -> Result<ResourceId, RuntimeError> {
        let key = transfer_key(resource_id)?;
        let mut tables = self.guard();
        let Some(entry) = tables.staging.get(key) else {
            return Err(RuntimeError::NotFound);
        };
        if &entry.principal != principal {
            return Err(RuntimeError::NotFound);
        }
        let scope = (entry.principal.clone(), entry.session.clone());
        check_offset(entry.bytes.len(), offset)?;
        if entry
            .bytes
            .len()
            .checked_add(chunk.len())
            .is_none_or(|len| len > self.limits.artifact_bytes)
        {
            return Err(failed("artifact exceeds maximum size", false));
        }
        let usage = tables.sessions.get(&scope).copied().unwrap_or_default();
        let next_session_bytes = usage
            .bytes
            .checked_add(chunk.len())
            .filter(|bytes| *bytes <= self.limits.session_bytes)
            .ok_or_else(|| failed("session artifact capacity exhausted", true))?;
        let next_total = tables
            .total_bytes
            .checked_add(chunk.len())
            .filter(|total| *total <= self.limits.total_bytes)
            .ok_or_else(|| failed("artifact storage capacity exhausted", true))?;
        if let Some(entry_mut) = tables.staging.get_mut(key) {
            entry_mut.bytes.extend_from_slice(chunk);
        }
        if let Some(session_usage) = tables.sessions.get_mut(&scope) {
            session_usage.bytes = next_session_bytes;
        }
        tables.total_bytes = next_total;
        Ok(resource_id.clone())
    }

    pub(super) fn finish(
        &self,
        principal: &Principal,
        resource_id: &ResourceId,
        offset: u64,
    ) -> Result<ResourceId, RuntimeError> {
        let key = transfer_key(resource_id)?;
        let mut tables = self.guard();
        let Some(entry) = tables.staging.get(key) else {
            return Err(RuntimeError::NotFound);
        };
        if &entry.principal != principal {
            return Err(RuntimeError::NotFound);
        }
        check_offset(entry.bytes.len(), offset)?;
        let Some(entry) = tables.staging.remove(key) else {
            return Err(RuntimeError::NotFound);
        };
        let entry_len = entry.bytes.len();
        let scope = (entry.principal.clone(), entry.session.clone());
        if let Some(usage) = tables.sessions.get_mut(&scope) {
            usage.in_flight = usage.in_flight.saturating_sub(1);
        }
        let blob_id = norte::BlobId::of(&entry.bytes);
        if tables.blobs.contains_key(&blob_id) {
            let owned = tables
                .blobs
                .get(&blob_id)
                .and_then(|b| b.owners.get(&entry.principal))
                .is_some_and(|s| s.contains(&entry.session));
            if owned {
                release_staging_charge(&mut tables, &scope, entry_len);
            } else if tables.sessions.get(&scope).map_or(0, |u| u.blobs)
                >= self.limits.session_blobs
            {
                release_staging_charge(&mut tables, &scope, entry_len);
                return Err(failed("session artifact blob count limit reached", true));
            } else {
                tables.total_bytes = tables.total_bytes.saturating_sub(entry_len);
                if let Some(blob) = tables.blobs.get_mut(&blob_id) {
                    blob.owners
                        .entry(entry.principal)
                        .or_default()
                        .insert(entry.session);
                }
                if let Some(usage) = tables.sessions.get_mut(&scope) {
                    usage.blobs = usage.blobs.saturating_add(1);
                }
            }
        } else {
            let session_full =
                tables.sessions.get(&scope).map_or(0, |u| u.blobs) >= self.limits.session_blobs;
            if tables.blobs.len() >= self.limits.blobs || session_full {
                release_staging_charge(&mut tables, &scope, entry_len);
                return Err(failed(
                    if session_full {
                        "session artifact blob count limit reached"
                    } else {
                        "artifact blob count limit reached"
                    },
                    true,
                ));
            }
            let owners = BTreeMap::from([(entry.principal, BTreeSet::from([entry.session]))]);
            tables.blobs.insert(
                blob_id,
                StoredBlob {
                    owners,
                    host_pinned: false,
                    bytes: entry.bytes,
                },
            );
            if let Some(usage) = tables.sessions.get_mut(&scope) {
                usage.blobs = usage.blobs.saturating_add(1);
            }
        }
        ArtifactId::new(blob_id)
            .to_resource_id()
            .map_err(|_| RuntimeError::InvalidIdentifier)
    }

    fn abort(
        &self,
        principal: &Principal,
        resource_id: &ResourceId,
    ) -> Result<ResourceId, RuntimeError> {
        let key = transfer_key(resource_id)?;
        let mut tables = self.guard();
        if tables
            .staging
            .get(key)
            .is_none_or(|entry| &entry.principal != principal)
        {
            return Err(RuntimeError::NotFound);
        }
        if let Some(removed) = tables.staging.remove(key) {
            let scope = (removed.principal, removed.session);
            if let Some(usage) = tables.sessions.get_mut(&scope) {
                usage.in_flight = usage.in_flight.saturating_sub(1);
            }
            release_staging_charge(&mut tables, &scope, removed.bytes.len());
        }
        Ok(resource_id.clone())
    }
}

fn release_staging_charge(
    tables: &mut super::ArtifactTables,
    scope: &(Principal, SessionId),
    bytes: usize,
) {
    tables.total_bytes = tables.total_bytes.saturating_sub(bytes);
    if let Some(usage) = tables.sessions.get_mut(scope) {
        usage.bytes = usage.bytes.saturating_sub(bytes);
    }
    tables.prune_session(scope);
}

fn transfer_key(resource_id: &ResourceId) -> Result<&str, RuntimeError> {
    resource_id
        .as_str()
        .strip_prefix(TRANSFER_RESOURCE_PREFIX)
        .ok_or(RuntimeError::NotFound)
}

fn check_offset(actual: usize, expected: u64) -> Result<(), RuntimeError> {
    let current = u64::try_from(actual).map_err(|_| RuntimeError::Conflict {
        reason: "artifact offset overflow".to_owned(),
    })?;
    if expected != current {
        return Err(RuntimeError::Conflict {
            reason: "artifact offset mismatch".to_owned(),
        });
    }
    Ok(())
}

impl ContentTransfer<NorthDomain> for ArtifactStore {
    fn transfer<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        request: &'a TransferRequest<NorthDomain>,
    ) -> RuntimeFuture<'a, ResourceId> {
        Box::pin(async move {
            match (&request.resource, &request.chunk) {
                (ResourceRef::Session(session), TransferChunk::Data(bytes))
                    if request.offset == 0 =>
                {
                    self.begin(ctx.principal(), session, bytes.as_slice())
                }
                (ResourceRef::Extension(ext), TransferChunk::Data(bytes))
                    if ext.kind.as_str() == ARTIFACT_EXTENSION_NAME
                        && is_transfer_resource_id(&ext.id) =>
                {
                    self.append(ctx.principal(), &ext.id, request.offset, bytes.as_slice())
                }
                (ResourceRef::Extension(ext), TransferChunk::Finish)
                    if ext.kind.as_str() == ARTIFACT_EXTENSION_NAME
                        && is_transfer_resource_id(&ext.id) =>
                {
                    self.finish(ctx.principal(), &ext.id, request.offset)
                }
                (ResourceRef::Extension(ext), TransferChunk::Abort)
                    if ext.kind.as_str() == ARTIFACT_EXTENSION_NAME
                        && is_transfer_resource_id(&ext.id) =>
                {
                    self.abort(ctx.principal(), &ext.id)
                }
                (ResourceRef::Extension(ext), TransferChunk::Abort)
                    if ext.kind.as_str() == ARTIFACT_EXTENSION_NAME
                        && is_release_resource_id(&ext.id) =>
                {
                    self.release_by_resource(ctx.principal(), &ext.id)
                }
                _ => Err(RuntimeError::InvalidIdentifier),
            }
        })
    }
}
