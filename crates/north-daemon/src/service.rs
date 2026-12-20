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

const USAGE: &str = "usage: northd --config <path> | northd --provision-sqlite <absolute-path> | northd extensions <sync|list|graph> --config <path>";
async fn entry() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if let Some(action) = admin::parse(&args)? {
        let output = task::spawn_blocking(move || admin::run(action)).await??;
        print!("{output}");
        return Ok(());
    }
    let [flag, path] = args.as_slice() else {
        return Err(USAGE.into());
    };
    if flag == "--config" {
        let path: PathBuf = path.into();
        return match north_extension_host::artifact_for(&path)? {
            north_extension_host::LauncherDecision::Stock => serve(path).await,
            north_extension_host::LauncherDecision::Composed(artifact) => {
                composed::exec(&artifact, &path)
            }
        };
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

struct LoadedInstance {
    runtime: RuntimeSettings,
    protocol: raep_server::ServerConfig,
    text: Option<wire::TextServices>,
    #[cfg(feature = "stock-sqlite")]
    database: Option<PathBuf>,
}

async fn load_instance(path: PathBuf) -> Result<LoadedInstance, Box<dyn std::error::Error>> {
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
            Ok(Some(wire::TextServices::new(
                text.descriptor,
                text.binding,
                bindings,
            )))
        }
        _ => Err(ProviderError::Configuration),
    })
    .await??;
    Ok(LoadedInstance {
        runtime,
        protocol,
        text,
        #[cfg(feature = "stock-sqlite")]
        database,
    })
}

async fn serve_loaded<F>(
    loaded: LoadedInstance,
    shutdown: F,
) -> Result<(), Box<dyn std::error::Error>>
where
    F: Future<Output = ()> + Send + 'static,
{
    let LoadedInstance {
        runtime,
        protocol,
        text,
        #[cfg(feature = "stock-sqlite")]
        database,
    } = loaded;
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

async fn serve(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let shutdown = shutdown_signal()?;
    let loaded = load_instance(path).await?;
    serve_loaded(loaded, shutdown).await
}

fn stock_operations() -> (OperationRegistry, fn(&ScopeCheck) -> bool) {
    (OperationRegistry::new(0, 16_384, 16_384), |_| false)
}

mod admin;
mod composed;
mod runner;
pub use composed::{CompiledComposition, CompiledExtension, start_composed};
pub use runner::run;
use runner::{serve_bound, shutdown_signal};
