//! Authorized session metadata lookup for operation extensions.
use async_trait::async_trait;
use north_extension_api::ServiceContract;
use raep_types::{Principal, SessionId};
use std::collections::BTreeSet;

use crate::RuntimeError;

/// Explicit agent-selection policy bound to an open RAEP session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionAgentPolicy {
    /// Fixed session bound to exactly one agent identity.
    Fixed(String),
    /// Workspace session restricted to an explicit allow-list of agent identities.
    WorkspaceAllowList(BTreeSet<String>),
    /// Workspace session permitted to select any agent authorized for the principal.
    WorkspaceAllAuthorized,
}

impl SessionAgentPolicy {
    /// Returns whether `agent` is permitted under this session policy.
    #[must_use]
    pub fn permits(&self, agent: &str) -> bool {
        match self {
            Self::Fixed(bound) => bound == agent,
            Self::WorkspaceAllowList(allowed) => allowed.contains(agent),
            Self::WorkspaceAllAuthorized => true,
        }
    }

    /// Returns the single fixed agent id when this is a fixed session.
    #[must_use]
    pub fn fixed_agent(&self) -> Option<&str> {
        match self {
            Self::Fixed(bound) => Some(bound.as_str()),
            Self::WorkspaceAllowList(_) | Self::WorkspaceAllAuthorized => None,
        }
    }
}

/// Read-only access to authorized session metadata.
///
/// Exposes only the session agent-selection policy needed by operation
/// extensions. Does not expose supervision, admission, cancellation, or store mutation.
#[async_trait]
pub trait SessionBinding: Send + Sync {
    /// Returns the agent-selection policy bound to an open owned session, or
    /// `None` for non-agent sessions (`Service` / `Extension`) or missing sessions.
    ///
    /// # Errors
    /// Returns a typed runtime failure when the lookup cannot be completed.
    async fn session_agent_policy(
        &self,
        principal: &Principal,
        session: &SessionId,
    ) -> Result<Option<SessionAgentPolicy>, RuntimeError>;
}

/// Host service identity for [`SessionBinding`].
pub struct SessionBindingContract;

impl ServiceContract for SessionBindingContract {
    type Service = dyn SessionBinding;

    const ID: &'static str = "north.session.binding";
    const VERSION: &'static str = "0.2.0";
}
