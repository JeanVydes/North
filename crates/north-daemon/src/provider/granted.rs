//! Admit only structured request fields covered by the operator's generation grant.
//!
//! The authority is the resolved binding, not a universal prohibition:
//! - Vendor request extensions are never granted by this host, so they are
//!   rejected with the SDK's typed capability error before the adapter runs.
//! - Prompt-cache boundaries are granted exactly when the resolved model
//!   declares a cache mechanism; an undeclared mechanism is not assumed.
//!
//! An unknown field and an unauthorized one are the same case because the
//! grant is the only source of permission. Continuity is not a request field:
//! it is forwarded from the bound adapter, which owns it.

use norte::{
    ContinuityAdapter, GenerationCapabilities, Model, ModelRef, ModelRequest, ModelStream,
};
use std::sync::Arc;

pub(super) struct Granted {
    inner: Arc<dyn Model>,
    cache_authorized: bool,
}

impl Granted {
    /// Wraps `inner`, deriving the cache grant from its declared capabilities.
    pub(super) fn new(inner: Arc<dyn Model>, capabilities: &GenerationCapabilities) -> Self {
        Self {
            inner,
            cache_authorized: !capabilities.cache_mechanisms().is_empty(),
        }
    }
}

#[async_trait::async_trait]
impl Model for Granted {
    fn reference(&self) -> &ModelRef {
        self.inner.reference()
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        self.inner.capabilities()
    }
    fn continuity(&self) -> &dyn ContinuityAdapter {
        self.inner.continuity()
    }

    async fn stream(&self, request: ModelRequest) -> norte::Result<ModelStream> {
        let feature = if !request.extensions.is_empty() {
            "vendor fields outside the deployment grant"
        } else if !request.cache_boundaries.is_empty() && !self.cache_authorized {
            "cache boundaries outside the deployment grant"
        } else {
            return self.inner.stream(request).await;
        };
        Err(norte::Error::Capability {
            model: self.reference().clone(),
            feature: feature.into(),
        })
    }
}
