//! Supervision error mapping and supervised request identities.

use norte_core::ModelRequest;
use north_extension_api::ExtensionId;
use north_inference_api::InferenceError;
use north_runtime::supervisor::BoundModel;
use north_runtime::supervisor::SupervisionError;
use north_runtime::{ExecutionId, Fingerprint, RequestKey, Submission};
use north_selection::BindingAlias;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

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

/// Commits the exact native request content at this boundary.
///
/// The SDK owns the request representation; its typed serialization is the
/// canonical encoding, so no second request format is introduced.
pub(super) fn request_digest(request: &ModelRequest) -> Result<String, InferenceError> {
    let encoded = serde_json::to_vec(request).map_err(|_| InferenceError::InvalidRequest)?;
    let mut hasher = Sha256::new();
    hasher.update(b"north:extension-request-body:v1");
    hasher.update(encoded);
    let mut out = String::with_capacity(64);
    for byte in hasher.finalize() {
        let _ = write!(out, "{byte:02x}");
    }
    Ok(out)
}

pub(super) fn proposal(
    extension: &ExtensionId,
    alias: &BindingAlias,
    binding: &BoundModel,
    execution: &ExecutionId,
    request_digest: &str,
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
        request_digest,
    ]))
    .map_err(|_| InferenceError::InvalidRequest)?;
    let parent = Submission::new(None, parent_key.clone(), base.clone(), execution.clone());
    Ok(Proposal {
        parent,
        parent_key,
        base,
    })
}

/// A child proposal, still unstamped: its key differs from the parent's and
/// its execution identity is fresh, and the dispatcher applies the deployment
/// commitment exactly once in its owner.
pub(super) fn child_proposal<E>(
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
    let child = ExecutionId::new(raep_types::ExecutionId::generate().to_string())
        .map_err(|_| SupervisionError::Binding)?;
    Ok(Submission::new(None, key, base.clone(), child))
}

/// Hard bounds on the native request this boundary accepts.
///
/// Capability checks cover the SDK's declared rules; these bounds cover the
/// work itself, independent of any provider.
pub(super) fn bounded(request: &ModelRequest) -> Result<(), InferenceError> {
    const MAX_MESSAGES: usize = 4096;
    const MAX_PARTS: usize = 65_536;
    const MAX_TOOLS: usize = 1024;
    const MAX_EXTENSIONS: usize = 64;
    const MAX_CACHE_BOUNDARIES: usize = 4096;
    let parts = request.messages.iter().fold(0_usize, |total, message| {
        total.saturating_add(message.parts.len())
    });
    let valid = request.messages.len() <= MAX_MESSAGES
        && parts <= MAX_PARTS
        && request.tools.len() <= MAX_TOOLS
        && request.extensions.len() <= MAX_EXTENSIONS
        && request.cache_boundaries.len() <= MAX_CACHE_BOUNDARIES;
    if valid {
        Ok(())
    } else {
        Err(InferenceError::InvalidRequest)
    }
}

fn collect_tokens(parts: &[norte_core::Part], out: &mut Vec<norte_core::ContinuityToken>) {
    for part in parts {
        if let Some(token) = part.continuity() {
            out.push(token.clone());
        }
        if let norte_core::Part::ToolResult(result) = part {
            collect_tokens(&result.parts, out);
        }
    }
}

/// Continuity tokens carried by a request.
pub(super) fn request_tokens(request: &ModelRequest) -> Vec<norte_core::ContinuityToken> {
    let mut out = Vec::new();
    for message in &request.messages {
        collect_tokens(&message.parts, &mut out);
    }
    out
}

/// Continuity tokens produced by a settled result.
pub(super) fn result_tokens(
    accumulated: &norte_core::Accumulated,
) -> Vec<norte_core::ContinuityToken> {
    let mut out = Vec::new();
    collect_tokens(&accumulated.parts, &mut out);
    out
}

/// Stable identity of one opaque continuity token.
pub(super) fn token_key(token: &norte_core::ContinuityToken) -> Option<String> {
    let encoded = serde_json::to_vec(token).ok()?;
    let mut hasher = Sha256::new();
    hasher.update(b"north:continuity-token:v1");
    hasher.update(encoded);
    let mut out = String::with_capacity(64);
    for byte in hasher.finalize() {
        let _ = write!(out, "{byte:02x}");
    }
    Some(out)
}
