//! Supervision error mapping and supervised request identities.

use north_extension_api::ExtensionId;
use north_inference_api::InferenceError;
use north_runtime::supervisor::BoundModel;
use north_runtime::supervisor::SupervisionError;
use north_runtime::{ExecutionId, Fingerprint, RequestKey, Submission};
use north_selection::BindingAlias;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::sync::atomic::AtomicU64;

/// Process-local nonce source for unique parent and child executions.
pub(super) static NEXT_EXECUTION: AtomicU64 = AtomicU64::new(0);

pub(super) fn map_supervision<E>(error: SupervisionError<E>) -> InferenceError
where
    E: std::error::Error + Send + Sync + 'static,
{
    match error {
        SupervisionError::Missing => InferenceError::Unauthorized,
        SupervisionError::Binding => InferenceError::IncompatibleContinuity,
        SupervisionError::Limits | SupervisionError::Unsupported => InferenceError::InvalidRequest,
        SupervisionError::Limit | SupervisionError::ObservationLimit => {
            InferenceError::CapacityExceeded
        }
        SupervisionError::Closed
        | SupervisionError::CancellationClosed
        | SupervisionError::CancellationLimit => InferenceError::ShuttingDown,
        SupervisionError::Conflict => InferenceError::ExecutionFailed {
            source: Box::new(ConflictCause),
        },
        SupervisionError::Corrupt => InferenceError::ExecutionFailed {
            source: Box::new(CorruptCause),
        },
        SupervisionError::Unknown
        | SupervisionError::IncompleteInference
        | SupervisionError::Task(_) => InferenceError::ExecutionFailed {
            source: Box::new(UncertainCause),
        },
        SupervisionError::Store(source) => InferenceError::ExecutionFailed {
            source: Box::new(source),
        },
        SupervisionError::Inference(source) => InferenceError::ExecutionFailed {
            source: Box::new(source),
        },
    }
}

#[derive(Debug, thiserror::Error)]
#[error("conflicting precondition")]
pub(super) struct ConflictCause;
#[derive(Debug, thiserror::Error)]
#[error("state failed integrity checks")]
pub(super) struct CorruptCause;
#[derive(Debug, thiserror::Error)]
#[error("the outcome is indeterminate")]
pub(super) struct UncertainCause;

pub(super) fn digest(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        let len = u64::try_from(part.len()).unwrap_or(u64::MAX);
        hasher.update(len.to_be_bytes());
        hasher.update(part.as_bytes());
    }
    let mut out = String::with_capacity(64);
    for byte in hasher.finalize() {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub(super) struct Proposal {
    pub(super) parent: Submission,
    pub(super) parent_key: RequestKey,
    pub(super) base: Fingerprint,
}

pub(super) fn proposal(
    extension: &ExtensionId,
    alias: &BindingAlias,
    binding: &BoundModel,
    execution: &ExecutionId,
) -> Result<Proposal, InferenceError> {
    let parent_key = RequestKey::new(digest(&[
        "north:extension-inference:v1",
        extension.as_str(),
        alias.as_str(),
        execution.as_str(),
    ]))
    .map_err(|_| InferenceError::InvalidRequest)?;
    let base = Fingerprint::new(digest(&[
        "north:extension-request:v1",
        extension.as_str(),
        alias.as_str(),
        binding.reference().provider.as_str(),
        binding.reference().model.as_str(),
        execution.as_str(),
    ]))
    .map_err(|_| InferenceError::InvalidRequest)?;
    let parent = Submission::new(None, parent_key.clone(), base.clone(), execution.clone());
    Ok(Proposal {
        parent,
        parent_key,
        base,
    })
}

/// The child execution is a distinct supervised request: it must never reuse
/// the parent behavior key, which would conflict on a different fingerprint.
pub(super) fn child_submission<E>(
    binding: &BoundModel,
    parent_key: &RequestKey,
    base: &Fingerprint,
    execution: &ExecutionId,
    attempt: u64,
) -> Result<Submission, SupervisionError<E>> {
    let key = RequestKey::new(digest(&[
        "north:extension-inference-child:v1",
        parent_key.as_str(),
        execution.as_str(),
        &attempt.to_string(),
    ]))
    .map_err(|_| SupervisionError::Binding)?;
    // A child execution is distinct from its parent: proposing the parent's
    // identifier would conflict with the already-admitted execution.
    let child = ExecutionId::new(format!(
        "extension-inference-child-{}-{}",
        std::process::id(),
        NEXT_EXECUTION.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
    .map_err(|_| SupervisionError::Binding)?;
    let candidate = Submission::new(None, key, base.clone(), child);
    binding
        .commitment(&candidate)
        .map_err(|_| SupervisionError::Binding)
}
