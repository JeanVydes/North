//! Admit only structured request fields covered by the operator's generation grant.
//!
//! The authority is the deployment grant: this host authorizes no vendor request
//! extensions and no prompt-cache boundaries, so both are rejected with the SDK's
//! typed capability error before the adapter sees the request. An unknown field
//! and an unauthorized one are the same case here because none is authorized; a
//! grant that admitted any would have to extend this boundary explicitly, and no
//! such configuration exists. Continuity is not a request field: it is forwarded
//! from the bound adapter, which owns it.
use norte::{
    ContinuityAdapter, GenerationCapabilities, Model, ModelRef, ModelRequest, ModelStream,
};
use std::sync::Arc;

pub(super) struct Granted(pub(super) Arc<dyn Model>);

#[async_trait::async_trait]
impl Model for Granted {
    fn reference(&self) -> &ModelRef {
        self.0.reference()
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        self.0.capabilities()
    }
    fn continuity(&self) -> &dyn ContinuityAdapter {
        self.0.continuity()
    }

    async fn stream(&self, request: ModelRequest) -> norte::Result<ModelStream> {
        if !request.extensions.is_empty() || !request.cache_boundaries.is_empty() {
            return Err(norte::Error::Capability {
                model: self.reference().clone(),
                feature: "vendor fields or cache boundaries outside the deployment grant".into(),
            });
        }
        self.0.stream(request).await
    }
}
