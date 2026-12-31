//! Chunked artifact upload and temporary-blob release helpers over `NorthClient`.

use super::connection::{ReplClient, ReplClientError};
use crate::repl::state::{AttachmentItem, AttachmentStage, verify_attachment_payload};
use norte_core::BlobId;
use north_domain::ArtifactId;
use std::str::FromStr;

impl ReplClient {
    /// Uploads the pre-verified `bytes` buffer verbatim without re-reading disk.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on limit, capability, or transfer failure.
    pub async fn upload_verified_attachment(
        &mut self,
        item: &mut AttachmentItem,
        bytes: &[u8],
    ) -> Result<String, ReplClientError> {
        match &item.stage {
            AttachmentStage::Uploaded { blob_id } | AttachmentStage::Persisted { blob_id } => {
                return Ok(blob_id.clone());
            }
            AttachmentStage::Staged
            | AttachmentStage::Uploading { .. }
            | AttachmentStage::Failed { .. } => {}
        }
        let total = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        item.stage = AttachmentStage::Uploading {
            sent_bytes: 0,
            total_bytes: total,
        };
        match self.inner.upload_artifact(bytes).await {
            Ok(artifact) => {
                let hex = artifact.blob_id().to_hex();
                item.stage = AttachmentStage::Uploaded {
                    blob_id: hex.clone(),
                };
                Ok(hex)
            }
            Err(err) => {
                item.stage = AttachmentStage::Failed {
                    reason: err.to_string(),
                };
                Err(err.into())
            }
        }
    }

    /// Reads, verifies against staged size/MIME/digest, and uploads a staged attachment.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on verification, I/O, limit, capability, or transfer failure.
    pub async fn upload_staged_attachment(
        &mut self,
        item: &mut AttachmentItem,
    ) -> Result<String, ReplClientError> {
        let Some(verified) = verify_attachment_payload(item)
            .map_err(|err| ReplClientError::Client(err.to_string()))?
        else {
            return match &item.stage {
                AttachmentStage::Uploaded { blob_id } | AttachmentStage::Persisted { blob_id } => {
                    Ok(blob_id.clone())
                }
                _ => Err(ReplClientError::Client(
                    "attachment missing verified payload".to_owned(),
                )),
            };
        };
        self.upload_verified_attachment(item, &verified.bytes).await
    }

    /// Best-effort release of a finalized temporary session blob once abandoned or persisted.
    pub async fn release_uploaded_blob(&mut self, blob_hex: &str) {
        if let Ok(blob_id) = BlobId::from_str(blob_hex) {
            let _ = self.inner.release_artifact(ArtifactId::new(blob_id)).await;
        }
    }
}
