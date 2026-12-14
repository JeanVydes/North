//! North's process composition: authorization, configured inference, durable state, and RAEP.

mod config;
#[cfg(target_os = "linux")]
#[path = "../../local_service/daemon.rs"]
mod local_instance;
#[cfg(target_os = "linux")]
mod local_launch;
#[cfg(target_os = "linux")]
#[path = "../../local_service.rs"]
mod local_service;
mod provider;
mod store;
mod supervisor;
mod wire;

use std::{io, path::PathBuf, process::ExitCode, sync::Arc, time::Duration};
use thiserror::Error;
use tokio::{net::TcpListener, task, time};
use tokio_util::sync::CancellationToken;

use config::Instance;
use provider::Provider;
use store::SqliteStore;
use supervisor::Supervisor;
use wire::Host;

#[derive(Debug, Error)]
enum DaemonError {
    #[error("usage: northd --config <path> [--instance <absolute-path>]")]
    Arguments,
    #[cfg(target_os = "linux")]
    #[error(transparent)]
    LocalLaunch(#[from] local_launch::Error),
    #[error("invalid or unavailable configuration")]
    Configuration(#[from] config::ConfigError),
    #[error("inference binding unavailable: {0}")]
    Provider(#[from] provider::ProviderError),
    #[error("storage initialization failed: {0}")]
    Store(#[from] store::Error),
    #[error("supervisor unavailable: {0}")]
    Supervisor(#[from] supervisor::SupervisionError),
    #[error("protocol carrier unavailable: {0}")]
    Wire(#[from] wire::WireError),
    #[error("daemon task failed")]
    Task(#[from] task::JoinError),
    #[error("daemon I/O failed")]
    Io(#[from] io::Error),
    #[error("daemon did not stop before its drain deadline")]
    Drain,
}

fn main() -> ExitCode {
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(DaemonError::from)
        .and_then(|runtime| {
            let result = runtime.block_on(serve());
            // The async drain owns the total deadline. Runtime destruction must
            // not add an indefinite wait for an outstanding blocking store call.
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

struct Launch {
    config: PathBuf,
    #[cfg(target_os = "linux")]
    instance: Option<PathBuf>,
}

fn launch() -> Result<Launch, DaemonError> {
    let mut args = std::env::args_os().skip(1);
    let (Some(flag), Some(path)) = (args.next(), args.next()) else {
        return Err(DaemonError::Arguments);
    };
    if flag != "--config" || path.is_empty() {
        return Err(DaemonError::Arguments);
    }
    #[cfg(target_os = "linux")]
    let instance = match (args.next(), args.next(), args.next()) {
        (None, None, None) => None,
        (Some(flag), Some(path), None) if flag == "--instance" => {
            let path = PathBuf::from(path);
            if !path.is_absolute() {
                return Err(DaemonError::Arguments);
            }
            Some(path)
        }
        _ => return Err(DaemonError::Arguments),
    };
    #[cfg(not(target_os = "linux"))]
    if args.next().is_some() {
        return Err(DaemonError::Arguments);
    }
    Ok(Launch {
        config: PathBuf::from(path),
        #[cfg(target_os = "linux")]
        instance,
    })
}

enum End {
    Signal(io::Result<()>),
    Carrier(Result<Result<(), wire::WireError>, task::JoinError>),
    Worker(Result<Result<(), supervisor::SupervisionError>, task::JoinError>),
}
async fn serve() -> Result<(), DaemonError> {
    let launch = launch()?;
    // A losing contender cannot open or reconcile the database or start serving.
    #[cfg(target_os = "linux")]
    let local = task::spawn_blocking({
        let instance = launch.instance;
        move || {
            instance
                .as_deref()
                .map(local_launch::Claim::acquire)
                .transpose()
        }
    })
    .await??;
    #[cfg(target_os = "linux")]
    let probe = local.as_ref().map(local_launch::Claim::probe);
    #[cfg(not(target_os = "linux"))]
    let probe = None;
    let path = launch.config;
    let Instance {
        listen,
        database,
        bearer,
        owner,
        parallelism,
        recovery_bound,
        provider,
    } = task::spawn_blocking(move || Instance::load(&path)).await??;
    let binding_fingerprint = provider.binding_fingerprint();
    let (provider, store) = task::spawn_blocking(move || -> Result<_, DaemonError> {
        Ok((Provider::open(provider)?, SqliteStore::open(&database)?))
    })
    .await??;
    let listener = TcpListener::bind(listen).await?;
    let address = listener.local_addr()?;
    let stop = CancellationToken::new();
    let (supervisor, mut worker) = Supervisor::start(
        store,
        provider,
        &owner,
        parallelism,
        recovery_bound,
        stop.clone(),
    )
    .await?;
    let host = Arc::new(Host::new(owner, supervisor, binding_fingerprint)?);
    let carrier_stop = stop.clone();
    let carrier = wire::prepare(
        listener,
        bearer,
        host,
        probe,
        carrier_stop.cancelled_owned(),
    )?;
    #[cfg(target_os = "linux")]
    let _local =
        task::spawn_blocking(move || local.map(|claim| claim.publish(address)).transpose())
            .await??;
    let mut carrier = task::spawn(carrier);
    eprintln!("northd: ready http://{address}");
    let end = tokio::select! {
        signal = shutdown_signal() => End::Signal(signal),
        result = &mut carrier => End::Carrier(result),
        result = &mut worker => End::Worker(result),
    };
    stop.cancel();
    let drained = time::timeout(Duration::from_secs(5), async move {
        match end {
            End::Signal(signal) => {
                let (transport, execution) = tokio::join!(carrier, worker);
                signal?;
                transport??;
                execution??;
            }
            End::Carrier(result) => {
                let execution = worker.await;
                result??;
                execution??;
            }
            End::Worker(result) => {
                let transport = carrier.await;
                result??;
                transport??;
            }
        }
        Ok(())
    })
    .await;
    drained.map_err(|_| DaemonError::Drain)?
}

#[cfg(unix)]
async fn shutdown_signal() -> io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result,
        _ = terminate.recv() => Ok(()),
    }
}

#[cfg(not(unix))]
async fn shutdown_signal() -> io::Result<()> {
    tokio::signal::ctrl_c().await
}
