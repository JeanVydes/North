//! North's process composition: authorization, configured inference, durable state, and RAEP.

mod config;
mod provider;
mod store;
mod wire;

use std::{io, path::PathBuf, process::ExitCode, sync::Arc, time::Duration};
use thiserror::Error;
use tokio::{net::TcpListener, task, time};
use tokio_util::sync::CancellationToken;

use config::{Instance, RuntimeSettings};
use norte::Model;
use north_runtime::{
    Store,
    supervisor::{SupervisionError, Supervisor},
};
use store::SqliteStore;
use wire::{Host, Observations};

#[derive(Debug, Error)]
enum DaemonError<E: std::error::Error + 'static> {
    #[error("usage: northd --config <path>")]
    Arguments,
    #[error("invalid or unavailable configuration")]
    Configuration(#[from] config::ConfigError),
    #[error("inference binding unavailable: {0}")]
    Provider(#[from] provider::ProviderError),
    #[error("storage initialization failed: {0}")]
    Store(#[source] E),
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

fn config_path<E: std::error::Error + 'static>() -> Result<PathBuf, DaemonError<E>> {
    let mut args = std::env::args_os().skip(1);
    let (Some(flag), Some(path), None) = (args.next(), args.next(), args.next()) else {
        return Err(DaemonError::Arguments);
    };
    if flag != "--config" {
        return Err(DaemonError::Arguments);
    }
    Ok(PathBuf::from(path))
}

enum End<E> {
    Signal(io::Result<()>),
    Carrier(Result<Result<(), wire::WireError>, task::JoinError>),
    Worker(Result<Result<(), SupervisionError<E>>, task::JoinError>),
}
async fn serve() -> Result<(), DaemonError<store::Error>> {
    let path = config_path()?;
    let Instance {
        runtime,
        database,
        provider,
    } = task::spawn_blocking(move || Instance::load(&path)).await??;
    let binding_fingerprint = provider.binding_fingerprint();
    let (provider, store) =
        task::spawn_blocking(move || -> Result<_, DaemonError<store::Error>> {
            Ok((
                provider::open(provider)?,
                SqliteStore::open(&database).map_err(DaemonError::Store)?,
            ))
        })
        .await??;
    run(runtime, store, provider, binding_fingerprint).await
}

async fn run<S: Store + Send + Sync + 'static, M: Model + 'static>(
    settings: RuntimeSettings,
    store: S,
    provider: M,
    binding_fingerprint: [u8; 32],
) -> Result<(), DaemonError<S::Error>> {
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
    let model = provider.reference().clone();
    let (supervisor, mut worker) = Supervisor::start(
        store,
        provider,
        &owner,
        parallelism,
        recovery_bound,
        stop.clone(),
    )
    .await?;
    let observations = Observations::new(owner.clone(), supervisor.observations());
    let host = Arc::new(Host::new(owner, supervisor, model, binding_fingerprint)?);
    let carrier_stop = stop.clone();
    let mut carrier = task::spawn(wire::serve(
        listener,
        bearer,
        host,
        observations,
        carrier_stop.cancelled_owned(),
    ));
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
    })
    .await;
    drained.map_err(|_| DaemonError::Drain)?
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
