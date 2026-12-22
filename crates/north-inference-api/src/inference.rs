//! The supervised native inference service.

use crate::continuity::{ContinuityLimits, InferenceResult, MessageProof};
use crate::error::InferenceError;
use crate::stream::InferenceStream;
use norte_core::ModelRequest;
use north_extension_api::ServiceContract;
use north_selection::BindingAlias;

/// One native inference request against an installed binding.
pub struct InferenceRequest {
    /// Installed binding that will execute the request.
    pub binding: BindingAlias,
    /// Complete native SDK request, including its model identity.
    pub request: ModelRequest,
    /// Evidence indexed into the native messages.
    pub continuity: Vec<MessageProof>,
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
    async fn infer(&self, request: InferenceRequest) -> Result<InferenceResult, InferenceError>;

    /// Starts one supervised streaming inference under North's authority.
    ///
    /// # Errors
    /// Distinguishes lifecycle state, binding authority, model mismatch,
    /// invalid input, continuity, capacity, cancellation and execution
    /// failure.
    async fn infer_stream(
        &self,
        request: InferenceRequest,
    ) -> Result<InferenceStream, InferenceError> {
        let _ = request;
        Err(InferenceError::InvalidRequest)
    }

    /// Returns the host-enforced continuity token and payload bounds applied to
    /// inference requests executed through this service.
    fn continuity_limits(&self) -> ContinuityLimits {
        ContinuityLimits::DEFAULT
    }
}

/// Marker for the host-owned inference service.
pub struct InferenceContract;

impl ServiceContract for InferenceContract {
    type Service = dyn InferenceService;

    const ID: &'static str = "north.inference.execute";
    const VERSION: &'static str = "1.0.0";
}
