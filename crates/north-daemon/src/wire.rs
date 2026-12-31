//! Loopback RAEP 3 endpoint. The caller owns execution shutdown and its deadline.

mod access;
mod artifacts;
mod gate;
mod host;
mod observe;

use access::Access;
pub(crate) use artifacts::ArtifactStore;
use axum::{
    Router,
    extract::Request,
    http::StatusCode,
    middleware::{self, Next},
    response::Response,
};
pub(crate) use gate::OperationGate;
pub(crate) use host::{Host, TextServices};
use north_operation_api::{NorthDomain, OperationRegistry, ScopeCheck};
use north_runtime::Store;
pub(crate) use observe::Observations;
use raep_server::{ProtocolServer, RuntimeBinding, ServerConfig};
use std::{net::SocketAddr, num::NonZeroUsize, sync::Arc};

/// Startup and serving failures; no credential or provider payload is retained.
#[derive(Debug, thiserror::Error)]
pub(crate) enum WireError {
    #[error("RAEP requires a loopback listener and an explicit bearer")]
    InvalidEndpoint,
    #[error("invalid RAEP limits")]
    Limits(#[from] raep_server::ConfigError),
    #[error("invalid RAEP adapter: {0}")]
    Adapter(&'static str),
}

/// Operator overrides for the stock RAEP profile. Protocol invariants stay in RAEP.
#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Limits {
    replay_events: Option<NonZeroUsize>,
    effect_tasks: Option<NonZeroUsize>,
    receipts_per_session: Option<NonZeroUsize>,
}

impl Limits {
    pub(crate) fn resolve(self) -> Result<ServerConfig, raep_server::ConfigError> {
        let mut config = ServerConfig::default();
        let count = |n| NonZeroUsize::new(n).unwrap_or(NonZeroUsize::MIN);
        config.connection.connections = count(32);
        config.admission.sessions = count(32);
        config.admission.receipts_per_session =
            self.receipts_per_session.unwrap_or_else(|| count(4096));
        config.admission.executions_per_session = count(8);
        config.admission.effect_tasks = self.effect_tasks.unwrap_or_else(|| count(16));
        config.admission.observation_tasks = count(32);
        config.replay.events = self.replay_events.unwrap_or_else(|| count(1024));
        config.replay.bytes = count(4 * 1024 * 1024);
        config.validate()?;
        Ok(config)
    }
}

// RAEP ships both carriers together. Do not expose the untested HTTP command
// and event endpoints or allow credentials in a query string.
async fn websocket_only(request: Request, next: Next) -> Result<Response, StatusCode> {
    if request.uri().query().is_some() || request.uri().path() != "/raep/v3/ws" {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(next.run(request).await)
}

async fn websocket_and_session(request: Request, next: Next) -> Result<Response, StatusCode> {
    if request.uri().query().is_some()
        || !matches!(request.uri().path(), "/raep/v3/ws" | "/raep/v3/session")
    {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(next.run(request).await)
}

/// Materialize the actual volatile RAEP carrier before announcing readiness.
pub(crate) fn prepare<S: Store + Send + Sync + 'static>(
    (address, bearer): (SocketAddr, String),
    config: ServerConfig,
    host: Host<S>,
    observations: Observations<S>,
    (operations, permits): (
        OperationRegistry,
        impl Fn(&ScopeCheck) -> bool + Send + Sync + 'static,
    ),
    cookie_sessions: Option<raep_http::CookieSessionPolicy>,
    durable_journal: Option<Arc<dyn raep_ports::DurableSessionJournal<NorthDomain>>>,
) -> Result<Router, WireError> {
    let host = Arc::new(host);
    let access = Access::new(
        bearer,
        Arc::clone(&host.agents),
        host.principal.clone(),
        host.gate.clone(),
        permits,
    )?;
    if !address.ip().is_loopback() {
        return Err(WireError::InvalidEndpoint);
    }
    let artifacts: Arc<ArtifactStore> = Arc::clone(&host.artifacts);
    let content_transfer: Arc<dyn raep_ports::ContentTransfer<NorthDomain>> = artifacts;
    let runtime = RuntimeBinding::new(
        host.clone(),
        host.clone(),
        host.clone(),
        Arc::new(observations),
        host.clone(),
        host.clone(),
        operations,
    )
    .with_content_transfer(content_transfer);
    let runtime = if host.text.is_some() {
        let name = raep_types::ExtensionName::new(north_selection::EXTENSION)
            .map_err(|_| WireError::Adapter("invalid extension name"))?;
        runtime.with_extension_offer(name)
    } else {
        runtime
    };
    let mut server = ProtocolServer::<NorthDomain>::with_runtime(config, runtime)?;
    if let Some(journal) = durable_journal {
        server = server.with_durable_journal(journal);
    }
    let state =
        raep_http::shared_state(server, access.clone(), access, 8).map_err(WireError::Adapter)?;
    match cookie_sessions {
        None => Ok(raep_http::router(state).layer(middleware::from_fn(websocket_only))),
        Some(policy) => {
            let state = Arc::try_unwrap(state)
                .map_err(|_| WireError::Adapter("shared state unexpectedly aliased"))?
                .with_cookie_sessions(policy);
            Ok(
                raep_http::router(Arc::new(state))
                    .layer(middleware::from_fn(websocket_and_session)),
            )
        }
    }
}
