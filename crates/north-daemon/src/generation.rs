//! Operator TOML configuration for automatic admission generation rotation.

use std::{
    num::{NonZeroU64, NonZeroUsize},
    time::Duration,
};

use north_runtime::supervisor::GenerationPolicy;
use serde::Deserialize;

/// Optional `[generation]` table overriding [`GenerationPolicy::default`].
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(
    clippy::struct_field_names,
    reason = "TOML field names mirror GenerationPolicy fields verbatim"
)]
pub(crate) struct GenerationSettings {
    max_admissions_per_session_generation: Option<NonZeroUsize>,
    max_sessionless_admissions_per_generation: Option<NonZeroUsize>,
    max_closed_sessions_per_generation: Option<NonZeroUsize>,
    max_retained_bytes_per_generation: Option<NonZeroUsize>,
    max_generation_age_millis: Option<NonZeroU64>,
}

impl GenerationSettings {
    /// Materializes a [`GenerationPolicy`], merging omitted fields with defaults.
    #[must_use]
    pub(crate) fn to_policy(self) -> GenerationPolicy {
        let mut policy = GenerationPolicy::default();
        if let Some(value) = self.max_admissions_per_session_generation {
            policy.max_admissions_per_session_generation = value;
        }
        if let Some(value) = self.max_sessionless_admissions_per_generation {
            policy.max_sessionless_admissions_per_generation = value;
        }
        if let Some(value) = self.max_closed_sessions_per_generation {
            policy.max_closed_sessions_per_generation = value;
        }
        if let Some(value) = self.max_retained_bytes_per_generation {
            policy.max_retained_bytes_per_generation = Some(value);
        }
        if let Some(millis) = self.max_generation_age_millis {
            policy.max_generation_age = Some(Duration::from_millis(millis.get()));
        }
        policy
    }
}

pub(crate) fn resolve_for_store<S: north_runtime::Store>(
    store: &S,
    explicit: Option<GenerationPolicy>,
) -> Result<Option<GenerationPolicy>, crate::config::ConfigError> {
    match explicit {
        Some(policy) if store.supports_generations() => Ok(Some(policy)),
        Some(_) => Err(crate::config::ConfigError::Invalid),
        None if store.supports_generations() => Ok(Some(GenerationPolicy::default())),
        None => Ok(None),
    }
}
