//! Authorized session-binding lookup exposed to extensions.

use north_operation_api::{RuntimeError, SessionAgentPolicy, SessionBinding};
use north_runtime::supervisor::Supervisor;
use north_runtime::{Owner, SessionAgentBinding, SessionId, Store};

pub(super) struct SessionBindingService<S: Store> {
    pub(super) supervisor: Supervisor<S>,
    pub(super) owner: Owner,
}

fn to_api_policy(binding: SessionAgentBinding) -> SessionAgentPolicy {
    match binding {
        SessionAgentBinding::Fixed(agent) => SessionAgentPolicy::Fixed(agent),
        SessionAgentBinding::WorkspaceAllowList(agents) => {
            SessionAgentPolicy::WorkspaceAllowList(agents)
        }
        SessionAgentBinding::WorkspaceAllAuthorized => SessionAgentPolicy::WorkspaceAllAuthorized,
    }
}

#[async_trait::async_trait]
impl<S: Store + Send + Sync + 'static> SessionBinding for SessionBindingService<S> {
    async fn session_agent_policy(
        &self,
        principal: &raep_types::Principal,
        session: &raep_types::SessionId,
    ) -> Result<Option<SessionAgentPolicy>, RuntimeError> {
        if principal.tenant.is_some()
            || principal.subject.as_str() != self.owner.principal().as_str()
        {
            return Err(RuntimeError::Denied {
                reason: "session principal is not the host owner".to_owned(),
            });
        }
        let id = SessionId::new(session.as_str()).map_err(|_| RuntimeError::InvalidIdentifier)?;
        let binding = self
            .supervisor
            .session_agent_policy(&self.owner, &id)
            .await
            .map_err(|error| match error {
                north_runtime::supervisor::SupervisionError::Missing => RuntimeError::NotFound,
                north_runtime::supervisor::SupervisionError::Unsupported => {
                    RuntimeError::Unsupported
                }
                north_runtime::supervisor::SupervisionError::Retired => RuntimeError::Conflict {
                    reason: "admission generation retired".to_owned(),
                },
                _ => RuntimeError::Failed {
                    message: "session lookup failed".to_owned(),
                    retryable: false,
                },
            })?;
        Ok(binding.map(to_api_policy))
    }
}
