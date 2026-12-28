//! Inference and service inputs shared by daemon entrypoints.

use north_runtime::supervisor::BoundModel;

/// Inference inputs shared by the stock, embedded and composed entrypoints.
pub(super) struct ComposedInput {
    pub(super) text: Option<crate::wire::TextServices>,
    pub(super) agents: std::sync::Arc<dyn north_agents::AgentRegistry>,
    pub(super) bindings: std::collections::BTreeMap<north_selection::BindingAlias, BoundModel>,
    pub(super) default: Option<north_selection::BindingAlias>,
    pub(super) grants: std::collections::BTreeMap<
        north_extension_api::ExtensionId,
        std::collections::BTreeSet<north_selection::BindingAlias>,
    >,
    pub(super) retention: crate::retention::RetentionLimits,
    pub(super) extensions: Option<super::ExtensionSetup>,
    pub(super) cookie_sessions: Option<raep_http::CookieSessionPolicy>,
    pub(super) generation: Option<north_runtime::supervisor::GenerationPolicy>,
    pub(super) durable_journal:
        Option<std::sync::Arc<dyn raep_ports::DurableSessionJournal<north_domain::NorthDomain>>>,
}

type OperationsBundle = (
    north_operation_api::OperationRegistry,
    Box<dyn Fn(&north_operation_api::ScopeCheck) -> bool + Send + Sync>,
);

#[allow(
    clippy::too_many_arguments,
    reason = "groups existing wire::prepare arguments without changing visibility"
)]
pub(super) fn build_router<S: north_runtime::Store + Send + Sync + 'static>(
    endpoint: (std::net::SocketAddr, String),
    protocol: raep_server::ServerConfig,
    owner: north_runtime::Owner,
    supervisor: north_runtime::supervisor::Supervisor<S>,
    host_deps: (
        Option<crate::wire::TextServices>,
        std::sync::Arc<dyn north_agents::AgentRegistry>,
        std::sync::Arc<crate::wire::ArtifactStore>,
        std::sync::Arc<crate::wire::OperationGate>,
    ),
    operations: OperationsBundle,
    cookie_sessions: Option<raep_http::CookieSessionPolicy>,
    durable_journal: Option<
        std::sync::Arc<dyn raep_ports::DurableSessionJournal<north_domain::NorthDomain>>,
    >,
) -> Result<axum::Router, super::DaemonError<S::Error>> {
    let (text, agents, artifacts, gate) = host_deps;
    let observations =
        crate::wire::Observations::new(owner.clone(), supervisor.observations(), gate.clone());
    let host = crate::wire::Host::new(owner, supervisor, text, agents, artifacts, gate)?;
    crate::wire::prepare(
        endpoint,
        protocol,
        host,
        observations,
        operations,
        cookie_sessions,
        durable_journal,
    )
    .map_err(super::DaemonError::from)
}
