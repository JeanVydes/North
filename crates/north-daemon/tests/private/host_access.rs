//! Host session classification, resource membership and service separation.

use super::{Host, OperationGate, TextServices};
use north_domain::{
    Message, NorthAgentId, NorthResource, NorthSessionTarget, ResourceRef,
    SessionId as RaepSessionId,
};
use north_operation_api::InvocationContext;
use north_runtime::supervisor::{SupervisionError, Supervisor};
use north_runtime::{
    Fingerprint, Owner, PrincipalId, RequestKey, ScopeId, SessionId as RuntimeSessionId,
    SessionKind,
};
use north_store_memory::Memory;
use raep_core::{Fingerprint as RaepFingerprint, OperationKey};
use raep_ports::{ExecutionControl, ResourceAccess, SessionAccess};
use raep_types::{
    CapabilitySet, ExtensionName, ExtensionResourceRef, InvocationId, Principal, ResourceId,
    SubjectId,
};
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::num::NonZeroUsize;
use std::sync::Arc;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Fixture {
    host: Host<Memory>,
    owner: Owner,
    principal: Principal,
    stop: tokio_util::sync::CancellationToken,
    worker: tokio::task::JoinHandle<Result<(), SupervisionError<Infallible>>>,
}

impl Fixture {
    async fn start(
        text: Option<TextServices>,
        agents: Arc<dyn north_agents::AgentRegistry>,
    ) -> Check<Self> {
        let owner = Owner::new(PrincipalId::new("owner")?, ScopeId::new("local")?);
        let principal = Principal {
            subject: SubjectId::new("owner")?,
            tenant: None,
        };
        let stop = tokio_util::sync::CancellationToken::new();
        let (supervisor, worker) = Supervisor::start(
            Memory::new(),
            &owner,
            NonZeroUsize::MIN,
            NonZeroUsize::MIN,
            stop.clone(),
        )
        .await?;
        let host = Host::new(
            owner.clone(),
            supervisor,
            text,
            agents,
            Arc::new(crate::wire::ArtifactStore::default()),
            Arc::new(OperationGate::default()),
        )?;
        Ok(Self {
            host,
            owner,
            principal,
            stop,
            worker,
        })
    }

    fn context(&self, resource: ResourceRef) -> InvocationContext {
        InvocationContext::new(
            OperationKey::new(self.principal.clone(), resource, InvocationId::generate()),
            RaepFingerprint::new([7; 32]),
            CapabilitySet::new(),
        )
    }

    async fn stop(self) -> Check {
        self.stop.cancel();
        self.worker.await??;
        Ok(())
    }
}

fn agent_registry() -> Check<Arc<dyn north_agents::AgentRegistry>> {
    let directory = tempfile::tempdir()?;
    std::fs::create_dir_all(directory.path().join("agents"))?;
    std::fs::write(
        directory.path().join("agents/build.toml"),
        "id = \"build\"\nname = \"Build\"\n[instructions]\ntext = \"fixture\"\n",
    )?;
    Ok(north_agents::load_registry(directory.path())?)
}

#[tokio::test]
async fn extension_resources_never_claim_membership_of_a_session() -> Check {
    let fixture = Fixture::start(None, north_agents::empty_registry()).await?;
    let session = RaepSessionId::new("service-session")?;
    let stored = RuntimeSessionId::new(session.as_str())?;
    fixture
        .host
        .supervisor
        .create(
            &fixture.owner,
            &RequestKey::new("service-key")?,
            &Fingerprint::new("service-fingerprint")?,
            &stored,
            None,
        )
        .await?;
    assert!(
        fixture
            .host
            .belongs_to(
                &fixture.principal,
                &session,
                &ResourceRef::Session(session.clone())
            )
            .await?
    );
    assert!(
        !fixture
            .host
            .belongs_to(
                &fixture.principal,
                &session,
                &ResourceRef::Extension(ExtensionResourceRef {
                    kind: ExtensionName::new("north.test")?,
                    id: ResourceId::new("resource-1")?,
                }),
            )
            .await?
    );
    assert!(
        !fixture
            .host
            .belongs_to(
                &fixture.principal,
                &session,
                &ResourceRef::Domain(NorthResource::Message(north_domain::NorthMessageId::new(
                    "message-1"
                )?,)),
            )
            .await?
    );
    fixture.stop().await
}

#[tokio::test]
async fn session_creation_does_not_consult_text_bindings_and_kinds_are_explicit() -> Check {
    let text = TextServices::new(
        north_selection::BindingAlias::new("missing-default")?,
        BTreeMap::new(),
    );
    let fixture = Fixture::start(Some(text), agent_registry()?).await?;
    let agent = NorthAgentId::new("build")?;

    let agent_session = fixture
        .host
        .create(
            &fixture.context(ResourceRef::Domain(NorthResource::Agent(agent.clone()))),
            &NorthSessionTarget::Agent(agent),
        )
        .await?;
    assert_eq!(
        fixture
            .host
            .supervisor
            .session_kind(
                &fixture.owner,
                &RuntimeSessionId::new(agent_session.as_str())?
            )
            .await?,
        Some(SessionKind::Agent)
    );
    // Agent-labelled sessions never fall back to the stock text projection.
    assert!(matches!(
        fixture
            .host
            .submit(
                &fixture.context(ResourceRef::Session(agent_session.clone())),
                &agent_session,
                Message::user("hi"),
            )
            .await,
        Err(north_operation_api::RuntimeError::Unsupported)
    ));

    let service_session = fixture
        .host
        .create(
            &fixture.context(ResourceRef::Server),
            &NorthSessionTarget::Service,
        )
        .await?;
    assert_eq!(
        fixture
            .host
            .supervisor
            .session_kind(
                &fixture.owner,
                &RuntimeSessionId::new(service_session.as_str())?
            )
            .await?,
        Some(SessionKind::Service)
    );

    let extension = ExtensionResourceRef {
        kind: ExtensionName::new("north.test")?,
        id: ResourceId::new("resource-1")?,
    };
    let extension_session = fixture
        .host
        .create(
            &fixture.context(ResourceRef::Extension(extension.clone())),
            &NorthSessionTarget::Extension(extension),
        )
        .await?;
    assert_eq!(
        fixture
            .host
            .supervisor
            .session_kind(
                &fixture.owner,
                &RuntimeSessionId::new(extension_session.as_str())?
            )
            .await?,
        Some(SessionKind::Extension)
    );
    fixture.stop().await
}

#[path = "host_access_workspace.rs"]
mod workspace;
