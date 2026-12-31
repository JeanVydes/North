//! Agent-workspace session policy validation tests.

use super::{Check, Fixture, agent_registry};
use north_domain::{AgentWorkspaceScope, Message, NorthAgentId, NorthSessionTarget, ResourceRef};
use north_runtime::{SessionAgentBinding, SessionId as RuntimeSessionId, SessionKind};
use raep_ports::{ExecutionControl, SessionAccess};
use std::collections::BTreeSet;

#[tokio::test]
async fn agent_workspace_sessions_validate_scope_and_reject_direct_submit() -> Check {
    let fixture = Fixture::start(None, agent_registry()?).await?;
    let known = NorthAgentId::new("build")?;
    let unknown = NorthAgentId::new("ghost")?;

    let empty = fixture
        .host
        .create(
            &fixture.context(ResourceRef::Server),
            &NorthSessionTarget::AgentWorkspace(
                AgentWorkspaceScope::AllowList(BTreeSet::default()),
            ),
        )
        .await;
    assert!(matches!(
        empty,
        Err(north_operation_api::RuntimeError::NotFound)
    ));

    let missing = fixture
        .host
        .create(
            &fixture.context(ResourceRef::Server),
            &NorthSessionTarget::AgentWorkspace(AgentWorkspaceScope::AllowList(
                [unknown].into_iter().collect(),
            )),
        )
        .await;
    assert!(matches!(
        missing,
        Err(north_operation_api::RuntimeError::NotFound)
    ));

    let allow_session = fixture
        .host
        .create(
            &fixture.context(ResourceRef::Server),
            &NorthSessionTarget::AgentWorkspace(AgentWorkspaceScope::AllowList(
                [known].into_iter().collect(),
            )),
        )
        .await?;
    let allow_rt = RuntimeSessionId::new(allow_session.as_str())?;
    assert_eq!(
        fixture
            .host
            .supervisor
            .session_kind(&fixture.owner, &allow_rt)
            .await?,
        Some(SessionKind::AgentWorkspace)
    );
    assert_eq!(
        fixture
            .host
            .supervisor
            .session_agent_policy(&fixture.owner, &allow_rt)
            .await?,
        Some(SessionAgentBinding::WorkspaceAllowList(
            ["build".to_owned()].into_iter().collect()
        ))
    );
    assert!(matches!(
        fixture
            .host
            .submit(
                &fixture.context(ResourceRef::Session(allow_session.clone())),
                &allow_session,
                Message::user("hi"),
            )
            .await,
        Err(north_operation_api::RuntimeError::Unsupported)
    ));

    let all_session = fixture
        .host
        .create(
            &fixture.context(ResourceRef::Server),
            &NorthSessionTarget::AgentWorkspace(AgentWorkspaceScope::AllAuthorized),
        )
        .await?;
    let all_rt = RuntimeSessionId::new(all_session.as_str())?;
    assert_eq!(
        fixture
            .host
            .supervisor
            .session_agent_policy(&fixture.owner, &all_rt)
            .await?,
        Some(SessionAgentBinding::WorkspaceAllAuthorized)
    );
    fixture.stop().await
}
