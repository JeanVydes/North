//! Compose a sealed database owner with the daemon lifecycle.
use std::{future::Future, io, sync::Arc, time::Duration};
use std::{path::PathBuf, process::ExitCode};
use thiserror::Error;
use tokio::{net::TcpListener, task, time};
use tokio_util::sync::CancellationToken;

use crate::{config::Instance, provider::ProviderError};
use crate::{
    config::RuntimeSettings,
    wire::{self, Host, Observations, OperationGate},
};
use norte::Model;
use north_runtime::{
    Store,
    supervisor::{BoundModel, SupervisionError, Supervisor},
};
use raep_ports::ScopeCheck;
use raep_server::OperationRegistry;
use raep_types::{AgentDescriptor, AgentId};

#[derive(Debug, Error)]
enum DaemonError<E: std::error::Error + 'static> {
    #[error("supervisor unavailable: {0}")]
    Supervisor(#[from] SupervisionError<E>),
    #[error("protocol carrier unavailable: {0}")]
    Wire(#[from] wire::WireError),
    #[error("daemon task failed")]
    Task(#[from] task::JoinError),
    #[error("daemon I/O failed")]
    Io(#[from] io::Error),
    #[error("daemon did not stop before its drain deadline")]
    Drain,
    #[error("invalid daemon settings")]
    Settings(#[from] crate::config::ConfigError),
    #[error("operation composition failed")]
    Composition,
}

/// Run the standard command-line daemon without contributed operations.
pub fn start() -> ExitCode {
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Box::<dyn std::error::Error>::from)
        .and_then(|runtime| {
            let result = runtime.block_on(entry());
            runtime.shutdown_timeout(Duration::ZERO);
            result
        });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("northd: {error}");
            ExitCode::FAILURE
        }
    }
}

const USAGE: &str = "usage: northd --config <path> | northd --provision-sqlite <absolute-path>";
async fn entry() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let (Some(flag), Some(path), None) = (args.next(), args.next(), args.next()) else {
        return Err(USAGE.into());
    };
    if flag == "--config" {
        return serve(path.into()).await;
    }
    if flag != "--provision-sqlite" {
        return Err(USAGE.into());
    }
    #[cfg(not(feature = "stock-sqlite"))]
    return Err("SQLite provisioning requires stock-sqlite".into());
    #[cfg(feature = "stock-sqlite")]
    provision(path.into()).await
}

#[cfg(feature = "stock-sqlite")]
async fn provision(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    // A local, create-only action. Never read service configuration or
    // credentials, construct a provider, bind a socket, or start recovery.
    if !path.is_absolute()
        || path.to_str().is_none_or(|name| {
            // Never claim an adjacent database's SQLite sidecar name.
            ["/", "/.", "-journal", "-wal", "-shm"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
        })
    {
        return Err(USAGE.into());
    }
    north_store_sql::sqlite_open::provision(path).await?;
    Ok(())
}

enum End<E> {
    Signal,
    Carrier(Result<io::Result<()>, task::JoinError>),
    Worker(Result<Result<(), SupervisionError<E>>, task::JoinError>),
}
async fn serve(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let shutdown = shutdown_signal()?;
    let Instance {
        runtime,
        protocol,
        #[cfg(feature = "stock-sqlite")]
        database,
        provider,
        text,
    } = task::spawn_blocking(move || Instance::load(&path)).await??;
    let text = task::spawn_blocking(move || match (provider, text) {
        (None, None) => Ok(None),
        (Some(config), Some(text)) => {
            let bindings = config.open()?;
            if !bindings.contains_key(&text.binding) {
                return Err(ProviderError::Deployment);
            }
            Ok(Some(wire::TextServices::new(
                text.descriptor,
                text.binding,
                bindings,
            )))
        }
        _ => Err(ProviderError::Configuration),
    })
    .await??;
    #[cfg(feature = "stock-sqlite")]
    if let Some(database) = database {
        north_store_sql::sqlite_open::run(database, move |store| {
            serve_bound(runtime, protocol, store, text, shutdown, |_| {
                Ok(stock_operations())
            })
        })
        .await??;
        return Ok(());
    }
    serve_bound(
        runtime,
        protocol,
        north_store_memory::Memory::new(),
        text,
        shutdown,
        |_| Ok(stock_operations()),
    )
    .await?;
    Ok(())
}

fn stock_operations() -> (OperationRegistry, fn(&ScopeCheck) -> bool) {
    (OperationRegistry::new(0, 16_384, 16_384), |_| false)
}

/// Run a loopback daemon with operations explicitly supplied by a trusted host.
///
/// The host owns the store lease through shutdown. Compose synchronously, without
/// effects, and give handlers only the capabilities they need. Operation grants
/// apply only to discovery and matching session-scoped calls for the authenticated
/// principal. Registration alone grants nothing. The host must validate the exact
/// resource and current controller at protected admission and bound handler work.
/// Bind the fingerprint to the exact deployed model and route, never its secret.
///
/// # Errors
/// Returns startup, composition, transport, supervisor or drain failures.
pub async fn run<S, M, P>(
    settings: RuntimeSettings,
    store: S,
    provider: M,
    binding_fingerprint: [u8; 32],
    shutdown: impl Future<Output = ()>,
    compose: impl FnOnce(&Supervisor<S>) -> Result<(OperationRegistry, P), Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>>
where
    S: Store + Send + Sync + 'static,
    M: Model + 'static,
    P: Fn(&ScopeCheck) -> bool + Send + Sync + 'static,
{
    serve_bound(
        settings,
        wire::Limits::default().resolve()?,
        store,
        Some(wire::TextServices::new(
            AgentDescriptor {
                id: AgentId::new("north")?,
                name: "North".to_owned(),
                description: Some("Single text inference".to_owned()),
                resources: vec![],
            },
            "text".to_owned(),
            std::collections::BTreeMap::from([(
                "text".to_owned(),
                BoundModel::new(Arc::new(provider), binding_fingerprint),
            )]),
        )),
        shutdown,
        compose,
    )
    .await?;
    Ok(())
}

async fn serve_bound<
    S: Store + Send + Sync + 'static,
    P: Fn(&ScopeCheck) -> bool + Send + Sync + 'static,
>(
    settings: RuntimeSettings,
    protocol: raep_server::ServerConfig,
    store: S,
    text: Option<wire::TextServices>,
    shutdown: impl Future<Output = ()>,
    compose: impl FnOnce(&Supervisor<S>) -> Result<(OperationRegistry, P), Box<dyn std::error::Error>>,
) -> Result<(), DaemonError<S::Error>> {
    settings.validate()?;
    let RuntimeSettings {
        listen,
        bearer,
        owner,
        parallelism,
        recovery_bound,
    } = settings;
    let listener = TcpListener::bind(listen).await?;
    let address = listener.local_addr()?;
    let stop = CancellationToken::new();
    let (supervisor, mut worker) =
        Supervisor::start(store, &owner, parallelism, recovery_bound, stop.clone()).await?;
    let gate = Arc::new(OperationGate::default());
    let router = (|| {
        let ops = compose(&supervisor).map_err(|_| DaemonError::Composition)?;
        let observations =
            Observations::new(owner.clone(), supervisor.observations(), gate.clone());
        let host = Host::new(owner, supervisor, text, gate.clone())?;
        wire::prepare((address, bearer), protocol, host, observations, ops)
            .map_err(DaemonError::from)
    })();
    let router = match router {
        Ok(router) => router,
        Err(error) => {
            stop.cancel();
            let _drained = worker.await;
            return Err(error);
        }
    };
    let carrier_stop = stop.clone();
    let mut carrier = task::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(carrier_stop.cancelled_owned())
            .await
    });
    eprintln!("northd: ready http://{address}");
    let end = tokio::select! {
        () = shutdown => End::Signal,
        result = &mut carrier => End::Carrier(result),
        result = &mut worker => End::Worker(result),
    };
    let in_flight = gate.close();
    stop.cancel();
    let drained = async move {
        let service = async {
            match end {
                End::Signal => {
                    let (transport, execution) = tokio::join!(carrier, worker);
                    transport??;
                    drained_worker(execution)?;
                }
                End::Carrier(result) => {
                    let execution = worker.await;
                    result??;
                    drained_worker(execution)?;
                }
                End::Worker(result) => {
                    let transport = carrier.await;
                    drained_worker(result)?;
                    transport??;
                }
            }
            Ok(())
        };
        let (result, ()) = tokio::join!(service, in_flight.wait());
        result
    };
    tokio::pin!(drained);
    tokio::select! {
        result = &mut drained => result,
        () = time::sleep(Duration::from_secs(5)) => {
            eprintln!("northd: drain deadline exceeded; waiting for owned tasks");
            drained.await?;
            Err(DaemonError::Drain)
        }
    }
}

fn drained_worker<E: std::error::Error + 'static>(
    result: Result<Result<(), SupervisionError<E>>, task::JoinError>,
) -> Result<(), DaemonError<E>> {
    match result? {
        Err(error) if error.is_settled_inference_failure() => {
            // Preserve the typed result until the composition has observed it.
            // Do not expose source diagnostics or fail an otherwise clean drain.
            eprintln!("northd: {error}");
            Ok(())
        }
        other => other.map_err(DaemonError::from),
    }
}

// Register synchronously before starting any owned daemon work. The
// returned future waits on receivers that are already subscribed.
fn shutdown_signal() -> io::Result<impl Future<Output = ()> + Send> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => (),
            _ = interrupt.recv() => (),
        }
    })
}
