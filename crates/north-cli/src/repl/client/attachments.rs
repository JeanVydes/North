//! Chunked artifact upload helper over `NorthClient::upload_artifact`.

use super::connection::{ReplClient, ReplClientError};
use crate::repl::state::{AttachmentItem, AttachmentSource, AttachmentStage};

impl ReplClient {
    /// Reads and uploads a staged attachment, updating its [`AttachmentStage`] truthfully.
    ///
    /// Short-circuits when the attachment is already [`AttachmentStage::Uploaded`] or
    /// [`AttachmentStage::Persisted`].
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on I/O, limit, capability, or transfer failure.
    pub async fn upload_staged_attachment(
        &mut self,
        item: &mut AttachmentItem,
    ) -> Result<String, ReplClientError> {
        match &item.stage {
            AttachmentStage::Uploaded { blob_id } | AttachmentStage::Persisted { blob_id } => {
                return Ok(blob_id.clone());
            }
            AttachmentStage::Staged
            | AttachmentStage::Uploading { .. }
            | AttachmentStage::Failed { .. } => {}
        }
        let owned;
        let bytes: &[u8] = match &item.source {
            AttachmentSource::File(path) => {
                owned = std::fs::read(path)?;
                &owned
            }
            AttachmentSource::Bytes { data, .. } => data.as_slice(),
        };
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
}
