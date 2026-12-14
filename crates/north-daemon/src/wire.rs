//! Loopback RAEP 2 endpoint. The caller owns execution shutdown and its deadline.

mod access;
#[cfg(test)]
mod authority;
mod host;
#[cfg(test)]
pub(crate) use host::identity;
mod observe;
mod operations;

use access::Access;
pub(crate) use access::ProbeIdentity;
use axum::{
    extract::Request,
    http::StatusCode,
    middleware::{self, Next},
    response::Response,
};
pub(crate) use host::Host;
use raep_server::{ProtocolServer, RuntimeBinding, ServerConfig};
use std::{future::Future, num::NonZeroUsize, sync::Arc};
use tokio::net::TcpListener;

/// Startup and serving failures; no credential or provider payload is retained.
#[derive(Debug, thiserror::Error)]
pub(crate) enum WireError {
    #[error("RAEP requires a loopback listener and an explicit bearer")]
    InvalidEndpoint,
    #[error("invalid operation identity")]
    OperationId(#[from] raep_types::IdentifierError),
    #[error("could not install typed operation")]
    Operation(#[from] raep_server::OperationError),
    #[error("invalid RAEP limits")]
    Limits(#[from] raep_server::ConfigError),
    #[error("invalid RAEP adapter: {0}")]
    Adapter(&'static str),
    #[error("RAEP listener failed")]
    Listener(#[from] std::io::Error),
}

fn limits(probe: Option<&ProbeIdentity>) -> ServerConfig {
    let mut config = ServerConfig {
        server_version: probe.map_or_else(
            || concat!("northd/", env!("CARGO_PKG_VERSION")).to_owned(),
            |identity| identity.server_version().to_owned(),
        ),
        ..ServerConfig::default()
    };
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

/// Validate and compose the loopback router before the launcher publishes
/// readiness. Poll the returned future to serve the already-bound listener.
/// The journal remains volatile; shutdown stops admission on upgraded sockets.
pub(crate) fn prepare(
    listener: TcpListener,
    bearer: String,
    host: Arc<Host>,
    probe: Option<ProbeIdentity>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<impl Future<Output = Result<(), WireError>> + Send + 'static, WireError> {
    if !listener.local_addr()?.ip().is_loopback() {
        return Err(WireError::InvalidEndpoint);
    }
    let config = limits(probe.as_ref());
    let (operations, status) = operations::register(host.clone())?;
    let access = Access::new(&bearer, host.clone(), status, probe)?;
    drop(bearer);
    let runtime = RuntimeBinding::new(
        Arc::new(access.clone()),
        host.clone(),
        host.clone(),
        host.clone(),
        host.clone(),
        host.clone(),
        operations,
    );
    let server = ProtocolServer::with_runtime(config, runtime)?;
    let state =
        raep_http::shared_state(server, access.clone(), access, 8).map_err(WireError::Adapter)?;
    let router = raep_http::router(state).layer(middleware::from_fn(websocket_only));
    Ok(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                shutdown.await;
                host.stop_admission();
            })
            .await?;
        Ok(())
    })
}

/// Isolated pinned dispatcher used by restart witnesses. Production remains volatile.
#[cfg(test)]
pub(crate) fn restart_server(
    host: Arc<Host>,
    execution: Arc<dyn raep_ports::ExecutionControl>,
    journal: Arc<dyn raep_ports::DurableSessionJournal>,
    bearer: &str,
) -> Result<
    (
        ProtocolServer,
        impl raep_ports::Authenticator<Error = raep_http::auth::AuthError>
        + raep_ports::Authorizer
        + Sync,
    ),
    WireError,
> {
    let mut config = limits(None);
    config.admission.ownership_lease = std::time::Duration::from_secs(120);
    let (operations, status) = operations::register(host.clone())?;
    let access = Access::new(bearer, host.clone(), status, None)?;
    let runtime = RuntimeBinding::new(
        Arc::new(access.clone()),
        host.clone(),
        execution,
        host.clone(),
        host.clone(),
        host,
        operations,
    );
    Ok((
        ProtocolServer::with_runtime(config, runtime)?.with_durable_journal(journal),
        access,
    ))
}
