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

/// Retained serialized size of one validated declaration. Counting stops once
/// `limit` is exceeded.
#[must_use]
pub(super) fn declaration_bytes(spec: &ToolSpec, limit: usize) -> usize {
    let mut remaining = limit;
    let mut total = spec
        .name
        .as_str()
        .len()
        .saturating_add(spec.description.len());
    if total > remaining {
        return usize::MAX;
    }
    remaining = remaining.saturating_sub(total);
    let parameters = json_cost(&spec.parameters, remaining);
    if parameters == usize::MAX {
        return usize::MAX;
    }
    total = total.saturating_add(parameters);
    remaining = limit.saturating_sub(total);
    let declaration = spec
        .declaration
        .as_ref()
        .map_or(0_usize, |value| json_cost(value, remaining));
    if declaration == usize::MAX {
        return usize::MAX;
    }
    total.saturating_add(declaration)
}

const MAX_JSON_DEPTH: usize = 64;

#[allow(
    clippy::disallowed_types,
    reason = "ToolSpec parameters are the SDK-owned JSON schema representation"
)]
enum JsonFrame<'a> {
    Array(std::slice::Iter<'a, serde_json::Value>),
    Object(serde_json::map::Values<'a>),
}

/// Iteratively checks JSON container nesting depth in `O(MAX_JSON_DEPTH)` memory.
#[allow(
    clippy::disallowed_types,
    reason = "ToolSpec parameters are the SDK-owned JSON schema representation"
)]
fn depth_exceeded(root: &serde_json::Value) -> bool {
    let mut stack: Vec<JsonFrame<'_>> = Vec::new();
    if !push_json_frame(root, &mut stack) {
        return true;
    }
    while let Some(frame) = stack.last_mut() {
        let next = match frame {
            JsonFrame::Array(iter) => iter.next(),
            JsonFrame::Object(iter) => iter.next(),
        };
        match next {
            Some(child) => {
                if !push_json_frame(child, &mut stack) {
                    return true;
                }
            }
            None => {
                let _ = stack.pop();
            }
        }
    }
    false
}

#[allow(
    clippy::disallowed_types,
    reason = "ToolSpec parameters are the SDK-owned JSON schema representation"
)]
fn push_json_frame<'a>(value: &'a serde_json::Value, stack: &mut Vec<JsonFrame<'a>>) -> bool {
    match value {
        serde_json::Value::Array(items) => {
            if stack.len() >= MAX_JSON_DEPTH {
                return false;
            }
            stack.push(JsonFrame::Array(items.iter()));
        }
        serde_json::Value::Object(fields) => {
            if stack.len() >= MAX_JSON_DEPTH {
                return false;
            }
            stack.push(JsonFrame::Object(fields.values()));
        }
        _ => {}
    }
    true
}

struct LimitedCounter {
    remaining: usize,
    written: usize,
}

impl std::io::Write for LimitedCounter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.len() > self.remaining {
            self.written = self.written.saturating_add(buf.len());
            self.remaining = 0;
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "budget exceeded",
            ));
        }
        self.remaining = self.remaining.saturating_sub(buf.len());
        self.written = self.written.saturating_add(buf.len());
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Serialized JSON byte count of one value, measured without allocating the
/// serialized form. Stops counting once `limit` is exceeded. This bounds
/// retained/declaration budget input, not a transport-frame guarantee.
#[allow(
    clippy::disallowed_types,
    reason = "ToolSpec parameters are the SDK-owned JSON schema representation"
)]
fn json_cost(value: &serde_json::Value, limit: usize) -> usize {
    if depth_exceeded(value) {
        return usize::MAX;
    }
    let mut out = LimitedCounter {
        remaining: limit,
        written: 0,
    };
    match serde_json::to_writer(&mut out, value) {
        Ok(()) => out.written,
        Err(_) if out.remaining == 0 => usize::MAX,
        Err(_) => usize::MAX,
    }
}
