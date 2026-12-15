//! Loopback RAEP 2 endpoint. The caller owns execution shutdown and its deadline.

mod access;
mod gate;
mod host;
mod observe;
#[cfg(test)]
mod operations;

use access::Access;
use axum::{
    extract::Request,
    http::StatusCode,
    middleware::{self, Next},
    response::Response,
};
pub(crate) use gate::OperationGate;
pub(crate) use host::Host;
use north_runtime::Store;
pub(crate) use observe::Observations;
use raep_server::{OperationRegistry, ProtocolServer, RuntimeBinding, ServerConfig};
use std::{future::Future, num::NonZeroUsize, sync::Arc};
use tokio::net::TcpListener;

/// Startup and serving failures; no credential or provider payload is retained.
#[derive(Debug, thiserror::Error)]
pub(crate) enum WireError {
    #[error("RAEP requires a loopback listener and an explicit bearer")]
    InvalidEndpoint,
    #[error("invalid RAEP limits")]
    Limits(#[from] raep_server::ConfigError),
    #[error("invalid RAEP adapter: {0}")]
    Adapter(&'static str),
    #[error("RAEP listener failed")]
    Listener(#[from] std::io::Error),
}

fn limits() -> ServerConfig {
    let mut config = ServerConfig::default();
    let count = |n| NonZeroUsize::new(n).unwrap_or(NonZeroUsize::MIN);
    config.connection.connections = count(32);
    config.admission.sessions = count(32);
    config.admission.receipts_per_session = count(128);
    config.admission.executions_per_session = count(8);
    config.admission.effect_tasks = count(16);
    config.admission.observation_tasks = count(32);
    config.replay.events = count(1024);
    config.replay.bytes = count(4 * 1024 * 1024);
    config
}

// RAEP ships both carriers together. Do not expose the untested HTTP command
// and event endpoints or allow credentials in a query string.
async fn websocket_only(request: Request, next: Next) -> Result<Response, StatusCode> {
    if request.uri().query().is_some() || request.uri().path() != "/raep/v2/ws" {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(next.run(request).await)
}

pub(crate) struct Composition<P> {
    pub operations: OperationRegistry,
    pub permits: P,
    pub journal: Option<Arc<dyn raep_ports::DurableSessionJournal>>,
}

/// Bind the official RAEP runtime with an optional durable session journal.
/// Shutdown closes new admissions independently of upgraded socket lifetimes.
pub(crate) async fn serve<S: Store + Send + Sync + 'static>(
    listener: TcpListener,
    bearer: String,
    host: Arc<Host<S>>,
    observations: Observations<S>,
    Composition {
        operations,
        permits,
        journal,
    }: Composition<impl Fn(&raep_ports::ScopeCheck) -> bool + Send + Sync + 'static>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), WireError> {
    let access = Access::new(
        bearer,
        host.agent.clone(),
        host.principal.clone(),
        host.gate.clone(),
        permits,
    )?;
    if !listener.local_addr()?.ip().is_loopback() {
        return Err(WireError::InvalidEndpoint);
    }
    let runtime = RuntimeBinding::new(
        host.clone(),
        host.clone(),
        host.clone(),
        Arc::new(observations),
        host.clone(),
        host.clone(),
        operations,
    );
    let mut config = limits();
    if journal.is_some() {
        config.replay.events = NonZeroUsize::new(128).unwrap_or(NonZeroUsize::MIN);
    }
    let server = ProtocolServer::with_runtime(config, runtime)?;
    let server = match journal {
        Some(journal) => server.with_durable_journal(journal),
        None => server,
    };
    let state =
        raep_http::shared_state(server, access.clone(), access, 8).map_err(WireError::Adapter)?;
    let router = raep_http::router(state).layer(middleware::from_fn(websocket_only));
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
}
