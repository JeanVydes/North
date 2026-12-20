//! The supervised native inference service.

use crate::error::InferenceError;
use norte_core::{Accumulated, ModelRequest};
use north_extension_api::ServiceContract;
use north_runtime::ExecutionId;
use north_selection::BindingAlias;

/// One native inference request against an installed binding.
pub struct InferenceRequest {
    /// Installed binding that will execute the request.
    pub binding: BindingAlias,
    /// Complete native SDK request, including its model identity.
    pub request: ModelRequest,
}

/// Executes one supervised inference under North's authority.
#[async_trait::async_trait]
pub trait InferenceService: Send + Sync {
    /// Runs the native request and returns the settled result.
    ///
    /// # Errors
    /// Distinguishes lifecycle state, binding authority, model mismatch,
    /// invalid input, continuity, capacity, cancellation and execution
    /// failure.
    async fn infer(
        &self,
        request: InferenceRequest,
    ) -> Result<(ExecutionId, Accumulated), InferenceError>;
}

/// Marker for the host-owned inference service.
pub struct InferenceContract;

impl ServiceContract for InferenceContract {
    type Service = dyn InferenceService;

    const ID: &'static str = "north.inference.execute";
    const VERSION: &'static str = "1.0.0";
}
