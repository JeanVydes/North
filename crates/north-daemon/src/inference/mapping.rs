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
        SupervisionError::Cancelled => InferenceError::Cancelled,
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
}

/// Commits the exact native request content at this boundary.
///
/// The SDK owns the request representation; its typed serialization is the
/// canonical encoding, so no second request format is introduced.
pub(super) fn request_digest(request: &ModelRequest) -> Result<String, InferenceError> {
    /// Hashes while counting, refusing to buffer an unbounded request copy.
    struct Hashing {
        hasher: Sha256,
        written: usize,
    }

    const MAX_ENCODED: usize = 16 * 1024 * 1024;

    impl std::io::Write for Hashing {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.written = self.written.saturating_add(bytes.len());
            if self.written > MAX_ENCODED {
                return Err(std::io::Error::other("request exceeds its encoded bound"));
            }
            self.hasher.update(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut hashing = Hashing {
        hasher: Sha256::new(),
        written: 0,
    };
    hashing.hasher.update(b"north:extension-request-body:v1");
    serde_json::to_writer(&mut hashing, request).map_err(|_| InferenceError::InvalidRequest)?;
    let mut out = String::with_capacity(64);
    for byte in hashing.hasher.finalize() {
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
    Ok(Proposal {
        parent: Submission::new(None, parent_key, base, execution.clone()),
    })
}

fn walk_tokens<'a>(
    parts: &'a [norte_core::Part],
    out: &mut Vec<&'a norte_core::ContinuityToken>,
    limit: usize,
) {
    for part in parts {
        if out.len() >= limit {
            return;
        }
        if let Some(token) = part.continuity() {
            out.push(token);
        }
        if let norte_core::Part::ToolResult(result) = part {
            walk_tokens(&result.parts, out, limit);
        }
    }
}

/// Continuity tokens carried by a request, borrowed and bounded.
pub(super) fn request_tokens(
    request: &ModelRequest,
    limit: usize,
) -> Vec<&norte_core::ContinuityToken> {
    let mut out = Vec::new();
    for message in &request.messages {
        if out.len() >= limit {
            break;
        }
        walk_tokens(&message.parts, &mut out, limit);
    }
    out
}

/// Continuity tokens produced by a settled result, borrowed and bounded.
pub(super) fn result_tokens(
    accumulated: &norte_core::Accumulated,
    limit: usize,
) -> Vec<&norte_core::ContinuityToken> {
    let mut out = Vec::new();
    walk_tokens(&accumulated.parts, &mut out, limit);
    out
}

/// Stable identity of one opaque continuity token.
pub(super) fn token_key(token: &norte_core::ContinuityToken) -> Option<String> {
    /// Counts without retaining the serialized token.
    struct Counting {
        hasher: Sha256,
        written: usize,
    }

    const MAX_TOKEN_BYTES: usize = 64 * 1024;

    impl std::io::Write for Counting {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.written = self.written.saturating_add(bytes.len());
            if self.written > MAX_TOKEN_BYTES {
                return Err(std::io::Error::other("continuity token exceeds its bound"));
            }
            self.hasher.update(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut counting = Counting {
        hasher: Sha256::new(),
        written: 0,
    };
    counting.hasher.update(b"north:continuity-token:v1");
    serde_json::to_writer(&mut counting, token).ok()?;
    let hasher = counting.hasher;
    let mut out = String::with_capacity(64);
    for byte in hasher.finalize() {
        let _ = write!(out, "{byte:02x}");
    }
    Some(out)
}

/// Maps a locally delivered generation failure onto the public contract.
pub(super) fn map_failure(failure: north_runtime::supervisor::GenerationFailure) -> InferenceError {
    use north_runtime::supervisor::GenerationFailure;
    match failure {
        GenerationFailure::Cancelled => InferenceError::Cancelled,
        GenerationFailure::Capacity => InferenceError::CapacityExceeded,
        GenerationFailure::InvalidRequest => InferenceError::InvalidRequest,
        GenerationFailure::Unauthorized => InferenceError::Unauthorized,
        GenerationFailure::Conflict => InferenceError::ExecutionFailed {
            source: Box::new(ConflictCause),
        },
        GenerationFailure::Corrupt => InferenceError::ExecutionFailed {
            source: Box::new(CorruptCause),
        },
        GenerationFailure::Provider(source) => InferenceError::ExecutionFailed {
            source: Box::new(source),
        },
        GenerationFailure::Committed(source) => InferenceError::ExecutionFailed { source },
        GenerationFailure::Unknown => InferenceError::ExecutionFailed {
            source: Box::new(UncertainCause),
        },
        GenerationFailure::Reported(category) => match category {
            north_runtime::supervisor::FailureCategory::Integrity => {
                InferenceError::ExecutionFailed {
                    source: Box::new(CorruptCause),
                }
            }
            north_runtime::supervisor::FailureCategory::Cancelled => InferenceError::Cancelled,
            north_runtime::supervisor::FailureCategory::Capacity => {
                InferenceError::CapacityExceeded
            }
            north_runtime::supervisor::FailureCategory::InvalidRequest => {
                InferenceError::InvalidRequest
            }
            north_runtime::supervisor::FailureCategory::Unauthorized => {
                InferenceError::Unauthorized
            }
            north_runtime::supervisor::FailureCategory::Conflict => {
                InferenceError::ExecutionFailed {
                    source: Box::new(ConflictCause),
                }
            }
            north_runtime::supervisor::FailureCategory::Provider
            | north_runtime::supervisor::FailureCategory::Indeterminate
            | north_runtime::supervisor::FailureCategory::Storage => {
                InferenceError::ExecutionFailed {
                    source: Box::new(UncertainCause),
                }
            }
        },
    }
}
