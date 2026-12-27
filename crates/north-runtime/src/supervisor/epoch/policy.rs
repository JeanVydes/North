//! Operator policy bounding monotonic admission generations and reclamation cadence.

use std::{num::NonZeroUsize, time::Duration};

const DEFAULT_MAX_ADMISSIONS: usize = 128;
const DEFAULT_MAX_CLOSED_SESSIONS: usize = 64;

/// Policy governing automatic generation rotation and guarded retirement.
///
/// The coordinator honors this policy only when the backing [`crate::Store`]
/// reports [`crate::Store::supports_generations`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenerationPolicy {
    /// Maximum fresh admissions before rotating an open session's generation.
    pub max_admissions_per_session_generation: NonZeroUsize,
    /// Maximum fresh sessionless admissions before rotating the sessionless generation.
    pub max_sessionless_admissions_per_generation: NonZeroUsize,
    /// Maximum closed sessions before rotating and retiring closed-session generations.
    pub max_closed_sessions_per_generation: NonZeroUsize,
    /// Optional retained-byte budget triggering rotation within a generation.
    pub max_retained_bytes_per_generation: Option<NonZeroUsize>,
    /// Optional maximum age before rotating an active generation on the next fresh admission.
    pub max_generation_age: Option<Duration>,
}

impl Default for GenerationPolicy {
    fn default() -> Self {
        let admissions = NonZeroUsize::new(DEFAULT_MAX_ADMISSIONS).unwrap_or(NonZeroUsize::MIN);
        let closed = NonZeroUsize::new(DEFAULT_MAX_CLOSED_SESSIONS).unwrap_or(NonZeroUsize::MIN);
        Self {
            max_admissions_per_session_generation: admissions,
            max_sessionless_admissions_per_generation: admissions,
            max_closed_sessions_per_generation: closed,
            max_retained_bytes_per_generation: None,
            max_generation_age: None,
        }
    }
}
