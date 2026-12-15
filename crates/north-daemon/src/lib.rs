//! Experimental Linux daemon composition. No extension is installed by default.
#![cfg(target_os = "linux")]

mod config;
mod provider;
mod service;
mod wire;

pub use config::RuntimeSettings;
pub use service::{run, start};

use raep_ports::{OperationHandler, ScopeCheck};
use raep_server::{OperationError, OperationRegistry};
use raep_types::{Idempotency, InvocationMode, Principal, ResourceKind, Scope, SideEffect};
use schemars::JsonSchema;
use serde::{Serialize, de::DeserializeOwned};
use std::sync::Arc;

type Grant = dyn Fn(&Principal, &ScopeCheck) -> bool + Send + Sync;

/// Trusted, bounded session reads. This is not a sandbox: handlers must not
/// mutate state, block, or spawn background work. RAEP owns dispatch.
pub struct SessionReads {
    registry: OperationRegistry,
    grant: Arc<Grant>,
}

impl Default for SessionReads {
    fn default() -> Self {
        Self::new(|_, _| false)
    }
}

impl SessionReads {
    /// Supply a synchronous decision for each discovery and invocation.
    /// No ordinary daemon scope is delegated.
    pub fn new(grant: impl Fn(&Principal, &ScopeCheck) -> bool + Send + Sync + 'static) -> Self {
        Self {
            registry: OperationRegistry::new(16, 16_384, 16_384),
            grant: Arc::new(grant),
        }
    }

    /// Register directly into RAEP. Validate the installed descriptor, not a
    /// second call to host code. A failed check discards the entire configuration.
    ///
    /// # Errors
    /// Rejects failed registration and contracts outside the immediate read profile.
    pub fn with_read<H>(mut self, handler: H) -> Result<Self, OperationError>
    where
        H: OperationHandler + 'static,
        H::Input: DeserializeOwned + Send + JsonSchema,
        H::Output: Serialize + JsonSchema,
    {
        self.registry.register(handler)?;
        for op in self.registry.descriptors() {
            if op.mode != InvocationMode::Immediate
                || op.side_effect != SideEffect::ReadOnly
                || op.idempotency != Idempotency::Natural
                || op.resources != [ResourceKind::Session]
                || !matches!(&op.scope, Scope::Extension(name) if name == &op.id.name)
            {
                return Err(OperationError::InvalidSchema);
            }
        }
        Ok(self)
    }
}
