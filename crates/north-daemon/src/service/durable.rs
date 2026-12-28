//! Persistent Memory + RAEP `PersistentJournal` host opening and embedding helpers.

use std::{num::NonZeroUsize, path::PathBuf, sync::Arc};

use north_domain::NorthDomain;
use north_operation_api::{OperationRegistry, ScopeCheck};
use north_runtime::{
    Store,
    supervisor::{BoundModel, GenerationPolicy, Supervisor},
};
use north_store_memory::{PersistentMemory, ResultLimits};
use raep_memory::PersistentJournal;
use raep_ports::DurableSessionJournal;
use std::future::Future;

use super::input::ComposedInput;
use super::{Model, RuntimeSettings, operations, runner, wire};

pub(super) fn stock_operations() -> (OperationRegistry, fn(&ScopeCheck) -> bool) {
    (
        OperationRegistry::new(
            operations::MAX_OPERATIONS,
            operations::MAX_OPERATION_SCHEMA_BYTES,
            operations::MAX_OPERATION_PAYLOAD_BYTES,
        ),
        |_| false,
    )
}

pub(super) async fn serve_persistent<F>(
    runtime: RuntimeSettings,
    protocol: raep_server::ServerConfig,
    dir: PathBuf,
    journal_dir: PathBuf,
    explicit_journal: bool,
    mut input: ComposedInput,
    shutdown: F,
) -> Result<(), Box<dyn std::error::Error>>
where
    F: Future<Output = ()> + Send + 'static,
{
    let limits = input.retention.result_limits()?;
    let (store, journal) = open_persistent_pair(
        dir,
        journal_dir,
        explicit_journal,
        limits,
        protocol.replay.events,
        protocol.admission.receipts_per_session,
    )
    .await?;
    input.durable_journal = Some(journal);
    runner::serve_bound(runtime, protocol, store, input, shutdown, |_| {
        Ok(stock_operations())
    })
    .await?;
    Ok(())
}

pub(super) async fn open_persistent_pair(
    dir: PathBuf,
    journal_dir: PathBuf,
    explicit_journal: bool,
    limits: ResultLimits,
    replay_events: NonZeroUsize,
    max_ops: NonZeroUsize,
) -> Result<
    (
        PersistentMemory,
        Arc<dyn DurableSessionJournal<NorthDomain>>,
    ),
    Box<dyn std::error::Error>,
> {
    let (store, journal) = tokio::task::spawn_blocking(
        move || -> Result<_, Box<dyn std::error::Error + Send + Sync>> {
            if !explicit_journal {
                match std::fs::symlink_metadata(&journal_dir) {
                    Ok(meta) => {
                        if !meta.is_dir()
                            || journal_dir
                                .canonicalize()
                                .map_err(|_| std::io::Error::other("invalid journal directory"))?
                                != journal_dir
                        {
                            return Err(std::io::Error::other("unsafe default journal path").into());
                        }
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            if meta.permissions().mode() & 0o077 != 0 {
                                return Err(std::io::Error::other(
                                    "default journal directory permissions must be 0700",
                                )
                                .into());
                            }
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        std::fs::create_dir(&journal_dir)?;
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            std::fs::set_permissions(
                                &journal_dir,
                                std::fs::Permissions::from_mode(0o700),
                            )?;
                        }
                    }
                    Err(err) => return Err(err.into()),
                }
            }
            let store = PersistentMemory::open(&dir, Some(limits))?;
            let journal =
                PersistentJournal::<NorthDomain>::open(&journal_dir, replay_events, max_ops)?;
            Ok((store, journal))
        },
    )
    .await?
    .map_err(|error| std::io::Error::other(error.to_string()))?;
    Ok((store, Arc::new(journal)))
}

/// Run a loopback daemon with optional explicit generation policy and durable RAEP journal.
///
/// # Errors
/// Returns startup, composition, transport, supervisor, or drain failures.
#[allow(
    clippy::too_many_arguments,
    reason = "extends north_daemon::run with optional GenerationPolicy and DurableSessionJournal"
)]
pub async fn run_with_journal<S, M, P>(
    settings: RuntimeSettings,
    store: S,
    provider: M,
    binding_fingerprint: [u8; 32],
    agents: Arc<dyn north_agents::AgentRegistry>,
    generation: Option<GenerationPolicy>,
    durable_journal: Option<Arc<dyn DurableSessionJournal<NorthDomain>>>,
    shutdown: impl Future<Output = ()>,
    compose: impl FnOnce(&Supervisor<S>) -> Result<(OperationRegistry, P), Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>>
where
    S: Store + Send + Sync + 'static,
    M: Model + 'static,
    P: Fn(&ScopeCheck) -> bool + Send + Sync + 'static,
{
    let provider: Arc<dyn Model> = Arc::new(provider);
    let alias = north_selection::BindingAlias::new("text")?;
    let bindings = std::collections::BTreeMap::from([(
        alias.clone(),
        BoundModel::new(Arc::clone(&provider), binding_fingerprint),
    )]);
    runner::serve_bound(
        settings,
        wire::Limits::default().resolve()?,
        store,
        ComposedInput {
            text: Some(wire::TextServices::new(alias.clone(), bindings.clone())),
            agents,
            bindings,
            default: Some(alias),
            grants: std::collections::BTreeMap::new(),
            retention: crate::retention::RetentionLimits::default(),
            extensions: None,
            cookie_sessions: None,
            generation,
            durable_journal,
        },
        shutdown,
        compose,
    )
    .await?;
    Ok(())
}
