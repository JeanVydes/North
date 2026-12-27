//! Compose a sealed database owner with the daemon lifecycle.
use std::{future::Future, io, sync::Arc, time::Duration};
use std::{path::PathBuf, process::ExitCode};
use thiserror::Error;
use tokio::{net::TcpListener, task};
use tokio_util::sync::CancellationToken;

use crate::{config::Instance, provider::ProviderError};
use crate::{
    config::RuntimeSettings,
    wire::{self, OperationGate},
};
use norte::Model;
use north_operation_api::{OperationRegistry, ScopeCheck};
use north_runtime::{
    Store,
    supervisor::{BoundModel, SupervisionError, Supervisor},
};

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
    #[error("extension composition failed: {0}")]
    Extensions(Box<dyn std::error::Error + Send + Sync>),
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
    agents: Arc<dyn north_agents::AgentRegistry>,
    bindings: std::collections::BTreeMap<north_selection::BindingAlias, BoundModel>,
    default: Option<north_selection::BindingAlias>,
    grants: std::collections::BTreeMap<
        north_extension_api::ExtensionId,
        std::collections::BTreeSet<north_selection::BindingAlias>,
    >,
    retention: crate::retention::RetentionLimits,
    storage: crate::config::ResolvedStorage,
    generation: Option<north_runtime::supervisor::GenerationPolicy>,
}

async fn load_instance(path: PathBuf) -> Result<LoadedInstance, Box<dyn std::error::Error>> {
    let Instance {
        runtime,
        protocol,
        storage,
        generation,
        provider,
        text,
        agents_directory,
        extension_grants,
        inference_default,
        retention,
    } = task::spawn_blocking(move || Instance::load(&path)).await??;
    // Bindings are installed independently of the stock RAEP text endpoint:
    // a configuration may expose native inference services to extensions
    // without enabling the public text projection.
    let (bindings, text) = task::spawn_blocking(move || match provider {
        Some(config) => {
            let bindings = config.open()?;
            match text {
                Some(text) => {
                    let services = wire::TextServices::new(text.binding, bindings.clone());
                    Ok((bindings, Some(services)))
                }
                None => Ok((bindings, None)),
            }
        }
        None => match text {
            Some(_) => Err(ProviderError::Configuration),
            None => Ok((std::collections::BTreeMap::new(), None)),
        },
    })
    .await??;
    let agents = task::spawn_blocking(move || match agents_directory {
        Some(directory) => north_agents::load_registry(&directory),
        None => Ok(north_agents::empty_registry()),
    })
    .await??;
    Ok(LoadedInstance {
        runtime,
        protocol,
        text,
        agents,
        bindings,
        default: inference_default,
        grants: extension_grants,
        retention,
        storage,
        generation,
    })
}

async fn serve_loaded<F>(
    loaded: LoadedInstance,
    shutdown: F,
    extensions: Option<ExtensionSetup>,
) -> Result<(), Box<dyn std::error::Error>>
where
    F: Future<Output = ()> + Send + 'static,
{
    let LoadedInstance {
        runtime,
        protocol,
        text,
        agents,
        bindings,
        default,
        grants,
        retention,
        storage,
        generation,
    } = loaded;
    let input = ComposedInput {
        text,
        agents,
        bindings,
        default,
        grants,
        retention,
        extensions,
        cookie_sessions: None,
        generation,
        durable_journal: None,
    };
    match storage {
        #[cfg(feature = "stock-sqlite")]
        crate::config::ResolvedStorage::Sqlite(database) => {
            north_store_sql::sqlite_open::run(database, move |store| {
                serve_bound(runtime, protocol, store, input, shutdown, |_| {
                    Ok(stock_operations())
                })
            })
            .await??;
        }
        crate::config::ResolvedStorage::PersistentMemory(dir) => {
            let limits = retention.result_limits()?;
            let store = north_store_memory::PersistentMemory::open(&dir, Some(limits))?;
            serve_bound(runtime, protocol, store, input, shutdown, |_| {
                Ok(stock_operations())
            })
            .await?;
        }
        crate::config::ResolvedStorage::Memory => {
            serve_bound(
                runtime,
                protocol,
                retention.memory()?,
                input,
                shutdown,
                |_| Ok(stock_operations()),
            )
            .await?;
        }
    }
    Ok(())
}

async fn serve(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let shutdown = shutdown_signal()?;
    let loaded = load_instance(path).await?;
    serve_loaded(loaded, shutdown, None).await
}

fn stock_operations() -> (OperationRegistry, fn(&ScopeCheck) -> bool) {
    (
        OperationRegistry::new(
            operations::MAX_OPERATIONS,
            operations::MAX_OPERATION_SCHEMA_BYTES,
            operations::MAX_OPERATION_PAYLOAD_BYTES,
        ),
        |_| false,
    )
}

mod admin;
mod composed;
mod cookies;
mod drain;
mod extensions;
mod input;
mod operations;
mod runner;

/// Every host-provided service declaration used by composition,
/// administration and runtime initialization. Each owning service module
/// declares its own reserved identities; this is the single union.
pub(super) fn reserved_host_services() -> Result<
    std::collections::BTreeSet<north_extension_host::HostServiceDeclaration>,
    north_extension_api::CompositionError,
> {
    let mut reserved = crate::inference::reserved_declarations()?;
    reserved.extend(operations::reserved_declarations()?);
    reserved.insert(
        north_extension_host::HostServiceDeclaration::new::<north_agents::AgentsContract>()
            .map_err(|_| north_extension_api::CompositionError::InvalidContractId)?,
    );
    Ok(reserved)
}
pub use composed::{CompiledComposition, CompiledExtension, start_composed};
pub use cookies::run_with_cookies;
use extensions::ExtensionSetup;
use input::ComposedInput;
pub use runner::run;
use runner::{serve_bound, shutdown_signal};
