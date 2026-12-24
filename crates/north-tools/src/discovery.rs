//! Bounded discovery resources for tool providers.

use crate::error::{DiscoveryLimit, DiscoveryResource, ToolCompositionError};
use norte_core::ToolSpec;
use std::time::Duration;

/// Bounds applied while consulting providers.
///
/// `wait` bounds one provider `tools()` future and `total_wait` is the
/// aggregate deadline for waiting on provider `tools()` futures across a
/// [`crate::ToolSnapshot::collect_with`] call (default 60 s), so the wait is
/// bounded by one explicit global deadline rather than `wait * providers`.
/// The aggregate deadline is checked before each provider call and caps each
/// individual timeout by the remaining time. It does not interrupt CPU work a
/// provider performs synchronously inside `tools()` before yielding, nor does
/// it bound the host's synchronous post-return validation, cloning or
/// composition; those are bounded by the contribution counts, group counts and
/// declaration bytes below. Each provider is responsible for bounding the
/// work and allocation inside its own [`crate::ToolProvider::tools`]
/// implementation before returning its contribution vector; these limits
/// enforce the retained snapshot after the provider returns, including all
/// validation and schema-cost checks. Schema *expansion* is owned by the
/// Norte SDK (`AnyFunction::spec`); these limits measure the already-expanded
/// declaration and therefore bound storage, not expansion cost.
#[derive(Clone, Copy, Debug)]
pub struct DiscoveryLimits {
    wait: Duration,
    total_wait: Duration,
    providers: usize,
    provider_contributions: usize,
    contributions: usize,
    groups: usize,
    declaration_bytes: usize,
}

impl Default for DiscoveryLimits {
    fn default() -> Self {
        Self {
            wait: Duration::from_secs(30),
            total_wait: Duration::from_secs(60),
            providers: 64,
            provider_contributions: 256,
            contributions: 1024,
            groups: 64,
            declaration_bytes: 8 * 1024 * 1024,
        }
    }
}

impl DiscoveryLimits {
    /// How long one provider `tools()` call may wait.
    #[must_use]
    pub fn wait(&self) -> Duration {
        self.wait
    }

    /// Replaces the per-provider wait.
    #[must_use]
    pub fn with_wait(mut self, wait: Duration) -> Self {
        self.wait = wait;
        self
    }

    /// Aggregate deadline for waiting on all provider `tools()` calls.
    #[must_use]
    pub fn total_wait(&self) -> Duration {
        self.total_wait
    }

    /// Replaces the aggregate provider-call wait deadline.
    #[must_use]
    pub fn with_total_wait(mut self, total_wait: Duration) -> Self {
        self.total_wait = total_wait;
        self
    }

    /// Maximum providers consulted.
    #[must_use]
    pub fn providers(&self) -> usize {
        self.providers
    }

    /// Maximum contributions from one provider.
    #[must_use]
    pub fn provider_contributions(&self) -> usize {
        self.provider_contributions
    }

    /// Maximum contributions in the whole snapshot.
    #[must_use]
    pub fn contributions(&self) -> usize {
        self.contributions
    }

    /// Maximum group labels per tool.
    #[must_use]
    pub fn groups(&self) -> usize {
        self.groups
    }

    /// Maximum aggregate declaration bytes.
    #[must_use]
    pub fn declaration_bytes(&self) -> usize {
        self.declaration_bytes
    }

    /// Enforces one bound.
    ///
    /// # Errors
    /// Returns the typed discovery-limit error when the value exceeds it.
    pub(super) fn check(
        &self,
        resource: DiscoveryResource,
        value: usize,
    ) -> Result<(), ToolCompositionError> {
        let limit = match resource {
            DiscoveryResource::Providers => self.providers,
            DiscoveryResource::ProviderContributions => self.provider_contributions,
            DiscoveryResource::Contributions => self.contributions,
            DiscoveryResource::Groups => self.groups,
            DiscoveryResource::DeclarationBytes => self.declaration_bytes,
        };
        if value > limit {
            return Err(ToolCompositionError::DiscoveryLimit(DiscoveryLimit {
                resource,
            }));
        }
        Ok(())
    }
}

/// Retained size of one validated declaration, without allocating a copy.
#[must_use]
pub(super) fn declaration_bytes(spec: &ToolSpec) -> usize {
    let parameters = json_cost(&spec.parameters, 0);
    let declaration = spec
        .declaration
        .as_ref()
        .map_or(0_usize, |value| json_cost(value, 0));
    spec.name
        .as_str()
        .len()
        .saturating_add(spec.description.len())
        .saturating_add(parameters)
        .saturating_add(declaration)
}

/// Bounded structural cost of one JSON value; depth is explicitly capped.
#[allow(
    clippy::disallowed_types,
    reason = "ToolSpec parameters are the SDK-owned JSON schema representation"
)]
fn json_cost(value: &serde_json::Value, depth: u8) -> usize {
    if depth > 64 {
        return usize::MAX;
    }
    match value {
        serde_json::Value::Null | serde_json::Value::Bool(_) => 8,
        serde_json::Value::Number(_) => 32,
        serde_json::Value::String(text) => text.len().saturating_add(2),
        serde_json::Value::Array(items) => items.iter().fold(2_usize, |total, item| {
            total.saturating_add(json_cost(item, depth.saturating_add(1)))
        }),
        serde_json::Value::Object(fields) => fields.iter().fold(2_usize, |total, (key, item)| {
            total
                .saturating_add(key.len())
                .saturating_add(json_cost(item, depth.saturating_add(1)))
        }),
    }
}
