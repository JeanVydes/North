//! North's process composition: authorization, configured inference, durable state, and RAEP.

mod config;
mod provider;
mod store;
mod wire;

use std::{future::Future, io, path::PathBuf, process::ExitCode, sync::Arc, time::Duration};
use thiserror::Error;
use tokio::{net::TcpListener, task, time};
use tokio_util::sync::CancellationToken;

use config::{Instance, RuntimeSettings, StorageBackend};
use norte::Model;
use north_runtime::{
    Store,
    supervisor::{SupervisionError, Supervisor},
};
use store::SqliteStore;
use wire::{Host, Observations, OperationGate};

#[derive(Debug, Error)]
enum DaemonError<E: std::error::Error + 'static> {
    #[error("usage: northd --config <path> | northd --provision-sqlite <absolute-path>")]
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
        .map_err(Box::<dyn std::error::Error>::from)
        .and_then(|runtime| {
            let result = runtime.block_on(entry());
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

async fn entry() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let (Some(flag), Some(path), None) = (args.next(), args.next(), args.next()) else {
        return Err(DaemonError::<store::Error>::Arguments.into());
    };
    if flag == "--config" {
        return serve(path.into()).await;
    }
    if flag != "--provision-sqlite" {
        return Err(DaemonError::<store::Error>::Arguments.into());
    }
    #[cfg(all(target_os = "linux", feature = "seaorm-sqlite"))]
    {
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
            return Err(DaemonError::<store::Error>::Arguments.into());
        }
        north_store_sql::sqlite_open::provision(path).await?;
        Ok(())
    }
    #[cfg(not(all(target_os = "linux", feature = "seaorm-sqlite")))]
    Err("SQLite provisioning requires Linux and the seaorm-sqlite feature".into())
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
        provider,
        storage_backend,
    } = task::spawn_blocking(move || Instance::load(&path)).await??;
    let binding_fingerprint = provider.binding_fingerprint();
    let provider = task::spawn_blocking(move || provider::open(provider)).await??;
    match storage_backend {
        StorageBackend::LegacySqlite => {
            let store = task::spawn_blocking(move || SqliteStore::open(&database))
                .await?
                .map_err(DaemonError::Store)?;
            run(
                runtime,
                store,
                provider,
                binding_fingerprint,
                DrainPolicy::LegacyDeadline,
                shutdown,
            )
            .await?;
        }
        StorageBackend::SeaormSqlite => {
            #[cfg(all(target_os = "linux", feature = "seaorm-sqlite"))]
            {
                north_store_sql::sqlite_open::run(database, move |store| {
                    run(
                        runtime,
                        store,
                        provider,
                        binding_fingerprint,
                        DrainPolicy::HoldLease,
                        shutdown,
                    )
                })
                .await??;
            }
            #[cfg(not(all(target_os = "linux", feature = "seaorm-sqlite")))]
            {
                return Err("configured storage backend is unavailable in this build".into());
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum DrainPolicy {
    LegacyDeadline,
    #[cfg(all(target_os = "linux", feature = "seaorm-sqlite"))]
    HoldLease,
}

async fn run<S: Store + Send + Sync + 'static, M: Model + 'static>(
    settings: RuntimeSettings,
    store: S,
    provider: M,
    binding_fingerprint: [u8; 32],
    drain_policy: DrainPolicy,
    shutdown: impl Future<Output = ()>,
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
            match drain_policy {
                DrainPolicy::LegacyDeadline => (),
                #[cfg(all(target_os = "linux", feature = "seaorm-sqlite"))]
                DrainPolicy::HoldLease => {
                    eprintln!("northd: drain deadline exceeded; waiting for owned tasks");
                    drained.await?;
                }
            }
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
#[cfg(unix)]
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

#[cfg(windows)]
fn shutdown_signal() -> io::Result<impl Future<Output = ()> + Send> {
    let mut interrupt = tokio::signal::windows::ctrl_c()?;
    Ok(async move {
        let _signal = interrupt.recv().await;
    })
}
