//! Typed outcomes of supervised generation.

use super::SupervisionError;
use norte_core::Accumulated;
use std::error::Error;

/// Typed category of a supervised generation that did not deliver a result.
///
/// It is the local delivery representation, not a second error hierarchy:
/// each variant is derived from the supervisor's own outcome.
#[derive(Debug, thiserror::Error)]
pub enum GenerationFailure {
    /// The execution was cancelled.
    #[error("inference was cancelled")]
    Cancelled,
    /// Admission or execution capacity was exhausted.
    #[error("admission capacity exhausted")]
    Capacity,
    /// The request was invalid for this binding.
    #[error("invalid generation request")]
    InvalidRequest,
    /// The resource is missing or outside the authorized owner.
    #[error("missing or unauthorized resource")]
    Unauthorized,
    /// The request conflicts with committed state.
    #[error("conflicting precondition")]
    Conflict,
    /// The admission generation has already been retired.
    #[error("admission generation retired")]
    Retired,
    /// Stored state failed integrity checks.
    #[error("state failed integrity checks")]
    Corrupt,
    /// The SDK reported a provider failure with its typed cause.
    #[error("provider inference failed")]
    Provider(#[source] norte_core::Error),
    /// A committed failure with its original cause, when one exists.
    #[error("committed failure")]
    Committed(#[source] Box<dyn Error + Send + Sync>),
    /// The outcome cannot be confirmed; never permission to retry.
    #[error("the outcome is indeterminate")]
    Unknown,
    /// Redacted category delivered when the original cause stays with the
    /// supervisor.
    #[error("inference work failed")]
    Reported(FailureCategory),
}

/// Redacted category of a failure delivered without its original cause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureCategory {
    /// The provider reported an inference failure.
    Provider,
    /// The outcome is indeterminate.
    Indeterminate,
    /// Stored state failed integrity checks.
    Integrity,
    /// A storage operation failed.
    Storage,
    /// The execution was cancelled.
    Cancelled,
    /// Capacity was exhausted.
    Capacity,
    /// The request was invalid.
    InvalidRequest,
    /// The resource is missing or outside the owner.
    Unauthorized,
    /// The request conflicts with committed state.
    Conflict,
    /// The admission generation has already been retired.
    Retired,
}

impl GenerationFailure {
    /// Recovers the supervisor error for a trusted in-runtime consumer.
    #[must_use]
    pub fn into_supervision<E: Error + 'static>(self) -> SupervisionError<E> {
        match self {
            Self::Cancelled => SupervisionError::Cancelled,
            Self::Capacity => SupervisionError::Limit,
            Self::InvalidRequest => SupervisionError::Limits,
            Self::Unauthorized => SupervisionError::Missing,
            Self::Conflict => SupervisionError::Conflict,
            Self::Retired => SupervisionError::Retired,
            Self::Corrupt => SupervisionError::Corrupt,
            Self::Provider(source) => SupervisionError::Inference(source),
            Self::Unknown => SupervisionError::Unknown,
            Self::Reported(category) => match category {
                FailureCategory::Integrity => SupervisionError::Corrupt,
                FailureCategory::Cancelled => SupervisionError::Cancelled,
                FailureCategory::Capacity => SupervisionError::Limit,
                FailureCategory::InvalidRequest => SupervisionError::Limits,
                FailureCategory::Unauthorized => SupervisionError::Missing,
                FailureCategory::Conflict => SupervisionError::Conflict,
                FailureCategory::Retired => SupervisionError::Retired,
                FailureCategory::Provider
                | FailureCategory::Indeterminate
                | FailureCategory::Storage => SupervisionError::Unknown,
            },
            Self::Committed(cause) => match cause.downcast::<E>() {
                Ok(source) => SupervisionError::Store(*source),
                Err(_) => SupervisionError::Unknown,
            },
        }
    }
}

impl GenerationFailure {
    /// Redacted category, leaving the original cause with the supervisor.
    pub(super) fn category<E: Error + 'static>(error: &SupervisionError<E>) -> Self {
        let category = match error {
            SupervisionError::Inference(_) => FailureCategory::Provider,
            SupervisionError::IncompleteInference
            | SupervisionError::ObservationLimit
            | SupervisionError::Unknown
            | SupervisionError::Task(_) => FailureCategory::Indeterminate,
            SupervisionError::Corrupt => FailureCategory::Integrity,
            SupervisionError::Store(_) => FailureCategory::Storage,
            SupervisionError::Cancelled => FailureCategory::Cancelled,
            SupervisionError::Limit
            | SupervisionError::Closed
            | SupervisionError::CancellationClosed
            | SupervisionError::CancellationLimit => FailureCategory::Capacity,
            SupervisionError::Binding
            | SupervisionError::Limits
            | SupervisionError::Unsupported => FailureCategory::InvalidRequest,
            SupervisionError::Missing => FailureCategory::Unauthorized,
            SupervisionError::Conflict => FailureCategory::Conflict,
            SupervisionError::Retired => FailureCategory::Retired,
        };
        Self::Reported(category)
    }
}

impl<E: Error + Send + Sync + 'static> From<SupervisionError<E>> for GenerationFailure {
    fn from(error: SupervisionError<E>) -> Self {
        match error {
            SupervisionError::Missing => Self::Unauthorized,
            SupervisionError::Binding
            | SupervisionError::Limits
            | SupervisionError::Unsupported => Self::InvalidRequest,
            SupervisionError::Limit
            | SupervisionError::ObservationLimit
            | SupervisionError::Closed
            | SupervisionError::CancellationClosed
            | SupervisionError::CancellationLimit => Self::Capacity,
            SupervisionError::Cancelled => Self::Cancelled,
            SupervisionError::Conflict => Self::Conflict,
            SupervisionError::Retired => Self::Retired,
            SupervisionError::Corrupt => Self::Corrupt,
            SupervisionError::Unknown
            | SupervisionError::IncompleteInference
            | SupervisionError::Task(_) => Self::Unknown,
            SupervisionError::Store(source) => Self::Committed(Box::new(source)),
            SupervisionError::Inference(source) => Self::Provider(source),
        }
    }
}

/// One locally delivered supervised generation result.
pub type GenerationOutcome = Result<Accumulated, GenerationFailure>;

/// Settled result of one supervised streaming generation, including any valid
/// partial output and observed usage recovered before cancellation or error.
#[derive(Debug)]
pub struct StreamOutcome {
    /// Final generation outcome.
    pub result: GenerationOutcome,
    /// Valid partial output and observed usage recovered when the stream ended
    /// early.
    pub partial: Option<Accumulated>,
}
