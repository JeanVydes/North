//! Typed failures of the inference contracts.

use norte_core::{ModelId, ProviderId};
use north_selection::BindingAlias;
use thiserror::Error;

/// A model selection could not be resolved to one authorized binding.
#[derive(Debug, Error)]
pub enum SelectionError {
    /// No installed binding carries this alias.
    #[error("binding {0} is not installed")]
    BindingUnavailable(BindingAlias),
    /// No installed binding carries this native model identity.
    #[error("model {provider}/{model} is not installed")]
    ModelUnavailable {
        /// Requested provider identity.
        provider: ProviderId,
        /// Requested model identity.
        model: ModelId,
    },
    /// Several installed bindings carry this native model identity.
    #[error("model {provider}/{model} selects more than one binding")]
    AmbiguousModel {
        /// Requested provider identity.
        provider: ProviderId,
        /// Requested model identity.
        model: ModelId,
    },
}

/// A supervised inference call failed.
#[derive(Error)]
pub enum InferenceError {
    /// The inference service is not yet active.
    #[error("inference service is not ready")]
    NotReady,
    /// The daemon is shutting down and accepts no new inference.
    #[error("inference service is shutting down")]
    ShuttingDown,
    /// The requested binding is not installed or not authorized.
    #[error("binding {0} is unavailable")]
    BindingUnavailable(BindingAlias),
    /// The request's model does not match the selected binding.
    #[error("request model does not match the selected binding")]
    ModelMismatch,
    /// The consumer is not authorized for this binding.
    #[error("binding is not authorized for this consumer")]
    Unauthorized,
    /// The native request is malformed or exceeds its limits.
    #[error("invalid inference request")]
    InvalidRequest,
    /// Opaque continuity cannot be verified for this binding.
    #[error("incompatible continuity")]
    IncompatibleContinuity,
    /// Existing admission or execution capacity is exhausted.
    #[error("inference capacity exceeded")]
    CapacityExceeded,
    /// The call or its consumer was cancelled.
    #[error("inference cancelled")]
    Cancelled,
    /// The supervised execution failed or settled without a usable result.
    #[error("inference execution failed")]
    ExecutionFailed {
        /// Original failure, when one exists.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
}

impl InferenceError {
    /// Wraps an original execution failure without disclosing its payload.
    #[must_use]
    pub fn execution(source: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self::ExecutionFailed {
            source: Box::new(source),
        }
    }

    /// Returns the normalized provider error when this failure came from a
    /// provider transport or wire error.
    #[must_use]
    pub fn provider_error(&self) -> Option<&norte_core::ProviderError> {
        let Self::ExecutionFailed { source } = self else {
            return None;
        };
        match source.downcast_ref::<norte_core::Error>() {
            Some(norte_core::Error::Provider(provider)) => Some(provider.as_ref()),
            _ => None,
        }
    }
}

impl std::fmt::Debug for InferenceError {
    // Sources may carry provider diagnostics; print only the category.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::NotReady => "NotReady",
            Self::ShuttingDown => "ShuttingDown",
            Self::BindingUnavailable(_) => "BindingUnavailable",
            Self::ModelMismatch => "ModelMismatch",
            Self::Unauthorized => "Unauthorized",
            Self::InvalidRequest => "InvalidRequest",
            Self::IncompatibleContinuity => "IncompatibleContinuity",
            Self::CapacityExceeded => "CapacityExceeded",
            Self::Cancelled => "Cancelled",
            Self::ExecutionFailed { .. } => "ExecutionFailed",
        };
        formatter.write_str(name)
    }
}
