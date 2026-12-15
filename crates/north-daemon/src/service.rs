//! Compose a sealed database owner with the daemon lifecycle.
use crate::{
    config::{Instance, RuntimeSettings},
    provider,
    wire::{self, Host, Observations, OperationGate},
};
use norte::Model;
use north_runtime::{
    Store,
    supervisor::{SupervisionError, Supervisor},
};
use raep_ports::ScopeCheck;
use raep_server::OperationRegistry;
use std::{future::Future, io, path::PathBuf, process::ExitCode, sync::Arc, time::Duration};
use thiserror::Error;
use tokio::{net::TcpListener, task, time};
use tokio_util::sync::CancellationToken;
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
    #[error("database does not permit the configured durable recovery mode")]
    JournalMode,
}
/// Run the standard command-line daemon without contributed operations.
pub fn start() -> ExitCode {
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Box::<dyn std::error::Error>::from)
        .and_then(|runtime| {
            let result = runtime.block_on(entry());
            // The sealed owner has closed its pool and released its lease.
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
async fn entry() -> Result<(), Box<dyn std::error::Error>> {
    const USAGE: &str = "usage: northd --config <path> | northd --provision-sqlite <absolute-path>";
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
    // A local, create-only action. Never read service configuration or
    // credentials, construct a provider, bind a socket, or start recovery.
    let path = PathBuf::from(path);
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
    Carrier(Result<Result<(), wire::WireError>, task::JoinError>),
    Worker(Result<Result<(), SupervisionError<E>>, task::JoinError>),
}
async fn serve(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let shutdown = shutdown_signal()?;
    let Instance {
        runtime,
        database,
        durable_recovery,
        provider,
    } = task::spawn_blocking(move || Instance::load(&path)).await??;
    let binding_fingerprint = provider.binding_fingerprint();
    let provider = task::spawn_blocking(move || provider::open(provider)).await??;
    north_store_sql::sqlite_open::run(database, move |store| async move {
        let mode_error = |_| DaemonError::JournalMode;
        let (store, journal) = if durable_recovery {
            let (store, journal) = store
                .with_journal(&runtime.owner)
                .await
                .map_err(mode_error)?;
            (
                store,
                Some(Arc::new(journal) as Arc<dyn raep_ports::DurableSessionJournal>),
            )
        } else {
            store.verify_journal_mode(false).await.map_err(mode_error)?;
            (store, None)
        };
        serve_bound(
            runtime,
            (store, journal),
            provider,
            binding_fingerprint,
            shutdown,
            |_| {
                Ok((
                    OperationRegistry::new(0, 16_384, 16_384),
                    |_: &ScopeCheck| false,
                ))
            },
        )
        .await
    })
    .await??;
    Ok(())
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
        (store, None),
        provider,
        binding_fingerprint,
        shutdown,
        compose,
    )
    .await?;
    Ok(())
}
async fn serve_bound<
    S: Store + Send + Sync + 'static,
    M: Model + 'static,
    P: Fn(&ScopeCheck) -> bool + Send + Sync + 'static,
>(
    settings: RuntimeSettings,
    (store, journal): (S, Option<Arc<dyn raep_ports::DurableSessionJournal>>),
    provider: M,
    binding_fingerprint: [u8; 32],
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
    let composition = compose(&supervisor).ok();
    let Some((operations, permits)) = composition else {
        stop.cancel();
        let _drained = worker.await;
        return Err(DaemonError::Composition);
    };
    let gate = Arc::new(OperationGate::default());
    let observations = Observations::new(owner.clone(), supervisor.observations(), gate.clone());
    let host = match Host::new(owner, supervisor, model, binding_fingerprint, gate.clone()) {
        Ok(host) => Arc::new(host),
        Err(error) => {
            stop.cancel();
            let _drained = worker.await;
            return Err(error.into());
        }
    };
    let carrier_stop = stop.clone();
    let mut carrier = task::spawn(wire::serve(
        listener,
        bearer,
        host,
        observations,
        wire::Composition {
            operations,
            permits,
            journal,
        },
        carrier_stop.cancelled_owned(),
    ));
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
