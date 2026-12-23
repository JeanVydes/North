//! Opaque evidence of native continuity issuance by a North instance.

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::fmt;

/// An authenticated, fixed-size continuity tag. It grants no authority.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContinuityProof([u8; 32]);

impl ContinuityProof {
    /// Finalizes the host's authenticated continuity input.
    #[doc(hidden)]
    #[must_use]
    pub fn sign(mac: Hmac<Sha256>) -> Self {
        Self(mac.finalize().into_bytes().into())
    }

    /// Verifies the host's authenticated continuity input in constant time.
    #[doc(hidden)]
    #[must_use]
    pub fn verify(&self, mac: Hmac<Sha256>) -> bool {
        mac.verify_slice(&self.0).is_ok()
    }
}

impl fmt::Debug for ContinuityProof {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ContinuityProof([redacted])")
    }
}

/// Associates issuance evidence with exactly one native request message.
#[derive(Clone, Debug)]
pub struct MessageProof {
    /// Zero-based index in the native request's messages.
    pub index: usize,
    /// Evidence for the ordered tokens in that message.
    pub proof: ContinuityProof,
}

/// A completed native inference and its optional continuity evidence.
pub struct InferenceResult {
    /// Host execution identity.
    pub execution: north_runtime::ExecutionId,
    /// Complete native result, including all parts and usage.
    pub accumulated: norte_core::Accumulated,
    /// Failure to produce evidence never changes the completed result.
    pub continuity: Result<Option<ContinuityProof>, EvidenceError>,
}

/// Evidence could not be produced for a completed result.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("continuity evidence exceeds its supported bounds")]
pub struct EvidenceError;

/// Host-enforced continuity bounds for one supervised inference request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContinuityLimits {
    /// Maximum continuity token objects accepted across all messages of one request.
    pub max_tokens: usize,
    /// Maximum raw payload bytes accepted for one continuity token.
    pub max_token_bytes: usize,
}

impl ContinuityLimits {
    /// Default host continuity bounds.
    pub const DEFAULT: Self = Self {
        max_tokens: 256,
        max_token_bytes: 64 * 1024,
    };
}

impl Default for ContinuityLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}
