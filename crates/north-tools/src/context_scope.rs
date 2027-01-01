//! Host-propagated authenticated `(principal, tenant, session)` scope on [`norte_core::ToolContext`].
//!
//! Allows tool providers (such as `north-shell`) to enforce principal/session
//! ownership without coupling `north-agent-loop` to any tool-specific crate or
//! adding new dependencies to `north-tools`.

#![expect(
    clippy::disallowed_types,
    reason = "norte_core::ToolContext::metadata stores serde_json::Value"
)]

use norte_core::ToolContext;
use serde_json::Value;

/// Metadata key carrying the authenticated principal subject identifier.
pub const SCOPE_SUBJECT_KEY: &str = "north.scope.subject";
/// Metadata key carrying the optional authenticated principal tenant identifier.
pub const SCOPE_TENANT_KEY: &str = "north.scope.tenant";
/// Metadata key carrying the authorized RAEP session identifier.
pub const SCOPE_SESSION_KEY: &str = "north.scope.session";

/// Authenticated principal/session scope carried inside [`ToolContext::metadata`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ToolSessionScope {
    /// Authenticated principal subject.
    pub subject: String,
    /// Optional authenticated principal tenant.
    pub tenant: Option<String>,
    /// Authorized RAEP session identifier.
    pub session: String,
}

impl ToolSessionScope {
    /// Attaches this authenticated scope onto `context` metadata.
    #[must_use]
    pub fn attach(self, mut context: ToolContext) -> ToolContext {
        context = context
            .with_metadata(SCOPE_SUBJECT_KEY, Value::String(self.subject))
            .with_metadata(SCOPE_SESSION_KEY, Value::String(self.session));
        if let Some(tenant) = self.tenant {
            context = context.with_metadata(SCOPE_TENANT_KEY, Value::String(tenant));
        }
        context
    }

    /// Reads the host-attached scope from `context`, returning `None` if absent or malformed.
    #[must_use]
    pub fn from_context(context: &ToolContext) -> Option<Self> {
        let subject = match context.metadata.get(SCOPE_SUBJECT_KEY)? {
            Value::String(s) if !s.is_empty() => s.clone(),
            _ => return None,
        };
        let session = match context.metadata.get(SCOPE_SESSION_KEY)? {
            Value::String(s) if !s.is_empty() => s.clone(),
            _ => return None,
        };
        let tenant = match context.metadata.get(SCOPE_TENANT_KEY) {
            Some(Value::String(t)) if !t.is_empty() => Some(t.clone()),
            Some(_) => return None,
            None => None,
        };
        Some(Self {
            subject,
            tenant,
            session,
        })
    }
}
