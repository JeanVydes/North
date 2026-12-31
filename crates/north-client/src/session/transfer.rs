//! Chunked artifact upload and abort helpers reusing RAEP `request.transfer`.

use super::NorthClient;
use crate::clock::ClientClock;
use crate::errors::ClientCoreError;
use north_domain::{
    ArtifactId, BoundedBytes, InvocationId, NorthDomain, Request, ResourceId, ResourceRef,
    Response, TransferChunk, TransferRequest, artifact_resource_ref,
};
use raep_client::Carrier;

impl<C: Carrier<NorthDomain>, K: ClientClock> NorthClient<C, K> {
    /// Safe chunk size leaving headroom for JSON array encoding inside the
    /// negotiated RAEP frame bound.
    #[must_use]
    pub fn transfer_chunk_limit(&self) -> usize {
        let frame = usize::try_from(self.inner.handshake().hello.limits.max_frame_bytes)
            .unwrap_or(BoundedBytes::MAX_LEN);
        // JSON encodes each byte up to 4 bytes (`255,`); reserve envelope headroom.
        let safe = frame.saturating_sub(4096).checked_div(6).unwrap_or(1);
        safe.clamp(1, BoundedBytes::MAX_LEN)
    }

    /// Sends one raw `request.transfer` chunk and awaits its server [`ResourceId`].
    ///
    /// # Errors
    /// Returns [`ClientCoreError::NotAttached`], capability, transport,
    /// rejection, or protocol errors.
    pub async fn send_transfer_chunk(
        &mut self,
        resource: ResourceRef,
        offset: u64,
        chunk: TransferChunk,
    ) -> Result<ResourceId, ClientCoreError<C::Error>> {
        let attachment = self.require_attachment()?.attachment.clone();
        let id = self
            .send_req(Request::Transfer(TransferRequest {
                attachment,
                invocation: InvocationId::generate(),
                resource,
                offset,
                chunk,
            }))
            .await?;
        let Response::Transferred(resource_id) = self.wait_reply(&id).await? else {
            return Err(ClientCoreError::Protocol("expected transferred response"));
        };
        Ok(resource_id)
    }

    /// Opens an in-flight artifact transfer on the active session.
    ///
    /// # Errors
    /// As for [`Self::send_transfer_chunk`].
    pub async fn begin_transfer(
        &mut self,
        first_chunk: &[u8],
    ) -> Result<ResourceId, ClientCoreError<C::Error>> {
        let session = self.require_attachment()?.session.clone();
        let bounded = BoundedBytes::new(first_chunk.to_vec())
            .map_err(|_| ClientCoreError::Limit("transfer chunk size out of bounds"))?;
        self.send_transfer_chunk(
            ResourceRef::Session(session),
            0,
            TransferChunk::Data(bounded),
        )
        .await
    }

    /// Finalizes an in-flight transfer and returns its canonical [`ArtifactId`].
    ///
    /// # Errors
    /// As for [`Self::send_transfer_chunk`] or [`ClientCoreError::Protocol`] if
    /// the returned id is not a canonical `blob:<hex>` identifier.
    pub async fn finish_transfer(
        &mut self,
        transfer_id: &ResourceId,
        offset: u64,
    ) -> Result<ArtifactId, ClientCoreError<C::Error>> {
        let resource = artifact_resource_ref(transfer_id.clone())
            .map_err(|_| ClientCoreError::Protocol("invalid artifact resource id"))?;
        let finalized = self
            .send_transfer_chunk(resource, offset, TransferChunk::Finish)
            .await?;
        ArtifactId::from_resource_id(&finalized)
            .map_err(|_| ClientCoreError::Protocol("expected finalized blob artifact id"))
    }

    /// Aborts an in-flight transfer so the server releases staging memory.
    ///
    /// # Errors
    /// As for [`Self::send_transfer_chunk`].
    pub async fn abort_transfer(
        &mut self,
        transfer_id: &ResourceId,
        offset: u64,
    ) -> Result<(), ClientCoreError<C::Error>> {
        let resource = artifact_resource_ref(transfer_id.clone())
            .map_err(|_| ClientCoreError::Protocol("invalid artifact resource id"))?;
        let _ = self
            .send_transfer_chunk(resource, offset, TransferChunk::Abort)
            .await?;
        Ok(())
    }

    /// Releases this session's ownership of a finalized temporary artifact blob.
    ///
    /// Underlying bytes are evicted on the server only when no other session or
    /// host pin retains the same content-addressed digest.
    ///
    /// # Errors
    /// As for [`Self::send_transfer_chunk`] or [`ClientCoreError::NotAttached`].
    pub async fn release_artifact(
        &mut self,
        artifact: ArtifactId,
    ) -> Result<(), ClientCoreError<C::Error>> {
        let session = self.require_attachment()?.session.clone();
        let resource = artifact
            .to_release_resource_ref(&session)
            .map_err(|_| ClientCoreError::Protocol("invalid artifact release resource id"))?;
        let _ = self
            .send_transfer_chunk(resource, 0, TransferChunk::Abort)
            .await?;
        Ok(())
    }

    /// Uploads `bytes` in bounded chunks over the active session's negotiated
    /// `content_transfer` capability, aborting the staging transfer on failure.
    ///
    /// # Errors
    /// Returns limit, capability, transport, rejection, or protocol errors.
    pub async fn upload_artifact(
        &mut self,
        bytes: &[u8],
    ) -> Result<ArtifactId, ClientCoreError<C::Error>> {
        if bytes.is_empty() {
            return Err(ClientCoreError::Limit("artifact payload is empty"));
        }
        let step = self.transfer_chunk_limit();
        let mut chunks = bytes.chunks(step);
        let first = chunks
            .next()
            .ok_or(ClientCoreError::Limit("artifact payload is empty"))?;
        let transfer_id = self.begin_transfer(first).await?;
        let mut offset = u64::try_from(first.len())
            .map_err(|_| ClientCoreError::Limit("artifact offset overflow"))?;
        let transfer_ref = artifact_resource_ref(transfer_id.clone())
            .map_err(|_| ClientCoreError::Protocol("invalid artifact resource id"))?;
        for slice in chunks {
            let bounded = BoundedBytes::new(slice.to_vec())
                .map_err(|_| ClientCoreError::Limit("transfer chunk size out of bounds"))?;
            if let Err(err) = self
                .send_transfer_chunk(transfer_ref.clone(), offset, TransferChunk::Data(bounded))
                .await
            {
                let _ = self.abort_transfer(&transfer_id, offset).await;
                return Err(err);
            }
            let len = u64::try_from(slice.len())
                .map_err(|_| ClientCoreError::Limit("artifact offset overflow"))?;
            offset = offset
                .checked_add(len)
                .ok_or(ClientCoreError::Limit("artifact offset overflow"))?;
        }
        match self.finish_transfer(&transfer_id, offset).await {
            Ok(artifact) => Ok(artifact),
            Err(err) => {
                let _ = self.abort_transfer(&transfer_id, offset).await;
                Err(err)
            }
        }
    }
}
