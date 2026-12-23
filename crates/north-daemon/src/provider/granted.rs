//! Admit only structured request fields covered by the operator's grant.
//!
//! Capability and authority are distinct facts, both required:
//! - Vendor request extensions are never granted by this host, so they are
//!   rejected with the SDK's typed capability error before the adapter runs.
//! - Prompt-cache boundaries are host controls, authorized only for the
//!   explicit cache mechanism, and only when the resolved capabilities declare
//!   that mechanism and the deployment grant authorizes it. Automatic caching
//!   needs no host boundaries and does not authorize them.
//!
//! Continuity is not a request field: it is forwarded from the bound adapter.

use norte::{
    CacheMechanism, ContinuityAdapter, Feature, GenerationCapabilities, Model, ModelRef,
    ModelRequest, ModelStream,
    http::{Quirk, Quirks},
};
use std::{collections::BTreeSet, sync::Arc};

pub(super) struct Granted {
    inner: Arc<dyn Model>,
    effective_capabilities: GenerationCapabilities,
    cache_authorized: bool,
}

impl Granted {
    /// Wraps `inner`; explicit cache boundaries require the explicit mechanism
    /// in both the resolved capabilities and the deployment grant (and no
    /// `NoPromptCacheBreakpoints` quirk). The exposed capabilities mirror what
    /// this deployment actually authorizes and supports.
    pub(super) fn new(
        inner: Arc<dyn Model>,
        capabilities: &GenerationCapabilities,
        grant: &BTreeSet<CacheMechanism>,
        quirks: &Quirks,
    ) -> Self {
        let cache_authorized = capabilities
            .cache_mechanisms()
            .contains(&CacheMechanism::Explicit)
            && grant.contains(&CacheMechanism::Explicit)
            && !quirks.contains(&Quirk::NoPromptCacheBreakpoints);
        let mut effective = capabilities.clone();
        if !cache_authorized {
            effective = effective.without_cache_mechanism(CacheMechanism::Explicit);
        }
        if quirks.contains(&Quirk::NoPromptCacheKey) {
            effective = effective.without_feature(Feature::PromptCacheKey);
        }
        Self {
            inner,
            effective_capabilities: effective,
            cache_authorized,
        }
    }
}

#[async_trait::async_trait]
impl Model for Granted {
    fn reference(&self) -> &ModelRef {
        self.inner.reference()
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        &self.effective_capabilities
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
