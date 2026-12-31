//! Chunked artifact upload helper over `NorthClient::upload_artifact`.

use super::connection::{ReplClient, ReplClientError};
use crate::repl::state::{AttachmentItem, AttachmentStage};

impl ReplClient {
    /// Reads and uploads a staged attachment, updating its [`AttachmentStage`] truthfully.
    ///
    /// # Errors
    /// Returns [`ReplClientError`] on I/O, limit, capability, or transfer failure.
    pub async fn upload_staged_attachment(
        &mut self,
        item: &mut AttachmentItem,
    ) -> Result<String, ReplClientError> {
        if let AttachmentStage::Uploaded { blob_id } = &item.stage {
            return Ok(blob_id.clone());
        }
        let bytes = std::fs::read(&item.path)?;
        let total = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        item.stage = AttachmentStage::Uploading {
            sent_bytes: 0,
            total_bytes: total,
        };
        match self.inner.upload_artifact(&bytes).await {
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
