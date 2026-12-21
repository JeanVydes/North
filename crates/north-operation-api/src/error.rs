//! Typed contribution failures.

use thiserror::Error;

/// Failure to contribute or describe one extension-owned operation.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum OperationError {
    /// The host registry rejected the contributed declaration.
    #[error("operation registration rejected")]
    Registration(#[source] raep_server::OperationError),
    /// The operation capability is closed or no longer available.
    #[error("operation contribution is unavailable")]
    Unavailable,
}

impl From<raep_server::OperationError> for OperationError {
    fn from(error: raep_server::OperationError) -> Self {
        Self::Registration(error)
    }
}
