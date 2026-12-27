//! The embeddable daemon entry point and its supervision binding.

use super::input::ComposedInput;
use super::operations::{HostServices, OperationServices};
use super::{
    Arc, CancellationToken, DaemonError, End, ExtensionSetup, Future, Model, OperationGate,
    OperationRegistry, RuntimeSettings, ScopeCheck, Store, Supervisor, TcpListener, io, task, wire,
};
use north_runtime::Owner;
/// Run a loopback daemon with operations explicitly supplied by a trusted host.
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
    agents: Arc<dyn north_agents::AgentRegistry>,
    shutdown: impl Future<Output = ()>,
    compose: impl FnOnce(&Supervisor<S>) -> Result<(OperationRegistry, P), Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>>
where
    S: Store + Send + Sync + 'static,
    M: Model + 'static,
    P: Fn(&ScopeCheck) -> bool + Send + Sync + 'static,
{
    super::cookies::run_with_cookies(
        settings,
        store,
        provider,
        binding_fingerprint,
        agents,
        None,
        shutdown,
        compose,
    )
    .await
}

pub(super) async fn serve_bound<
    S: Store + Send + Sync + 'static,
    P: Fn(&ScopeCheck) -> bool + Send + Sync + 'static,
>(
    settings: RuntimeSettings,
    protocol: raep_server::ServerConfig,
    store: S,
    mut input: ComposedInput,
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
    let provenance = crate::inference::provenance::Provenance::open(
        input.extensions.as_ref().map(|setup| setup.root.root()),
    )?;
    let listener = TcpListener::bind(listen).await?;
    let address = listener.local_addr()?;
    let stop = CancellationToken::new();
    let policy = crate::generation::resolve_for_store(&store, input.generation.take())?;
    let (supervisor, worker) = Supervisor::start_with_policy(
        store,
        &owner,
        parallelism,
        recovery_bound,
        policy,
        stop.clone(),
    )
    .await?;
    let gate = Arc::new(OperationGate::default());
    let activation = Arc::new(crate::inference::Activation::new());
    let revoked = CancellationToken::new();
    let retention = input.retention;
    let prepared = prepare_services(
        &supervisor,
        &owner,
        &mut input,
        activation.clone(),
        revoked.clone(),
        Arc::new(provenance),
        compose,
    );
    let started = start_host(
        &supervisor,
        &owner,
        revoked.clone(),
        prepared,
        Arc::clone(&input.agents),
        input.extensions,
        retention,
    )
    .await;
    let agents = Arc::clone(&input.agents);
    let (ops, permits, running, text) = match started {
        Ok(started) => started,
        Err(error) => {
            stop.cancel();
            let _ = worker.await;
            return Err(error);
        }
    };
    activation.activate();
    let host_deps = (text, agents, gate.clone());
    let router = super::input::build_router(
        (address, bearer),
        protocol,
        owner,
        supervisor,
        host_deps,
        (ops, permits),
        input.cookie_sessions.take(),
        input.durable_journal.take(),
    );
    let router = match router {
        Ok(router) => router,
        Err(error) => {
            activation.shutdown();
            revoked.cancel();
            if let Some(running) = running {
                let _ = running.shutdown().await;
            }
            stop.cancel();
            let _drained = worker.await;
            return Err(error);
        }
    };
    let outcome = run_carrier::<S>(
        listener, address, router, stop, gate, activation, revoked, worker, shutdown,
    )
    .await;
    finish_extensions(running, outcome).await
}

#[allow(
    clippy::too_many_arguments,
    reason = "drains the carrier, supervisor worker, and extension gates together"
)]
async fn run_carrier<S: Store + Send + Sync + 'static>(
    listener: TcpListener,
    address: std::net::SocketAddr,
    router: axum::Router,
    stop: CancellationToken,
    gate: Arc<OperationGate>,
    activation: Arc<crate::inference::Activation>,
    revoked: CancellationToken,
    mut worker: task::JoinHandle<Result<(), north_runtime::supervisor::SupervisionError<S::Error>>>,
    shutdown: impl Future<Output = ()>,
) -> Result<(), DaemonError<S::Error>> {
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
    activation.shutdown();
    revoked.cancel();
    super::drain::settle(super::drain::drain::<S>(end, carrier, worker, in_flight)).await
}
type PreparedServices<S, P> = (
    (OperationRegistry, P),
    crate::inference::InferenceServices<S>,
    Option<wire::TextServices>,
);

type HostOps = (
    OperationRegistry,
    Box<dyn Fn(&ScopeCheck) -> bool + Send + Sync>,
    Option<north_extension_host::RunningExtensions>,
    Option<wire::TextServices>,
);

async fn start_host<S, P>(
    supervisor: &Supervisor<S>,
    owner: &Owner,
    revoked: CancellationToken,
    prepared: Result<PreparedServices<S, P>, DaemonError<S::Error>>,
    agents: Arc<dyn north_agents::AgentRegistry>,
    extensions: Option<ExtensionSetup>,
    retention: crate::retention::RetentionLimits,
) -> Result<HostOps, DaemonError<S::Error>>
where
    S: Store + Send + Sync + 'static,
    P: Fn(&ScopeCheck) -> bool + Send + Sync + 'static,
{
    let ((ops, permits), source, text) = prepared?;
    let operations = OperationServices::new(ops, supervisor, owner, revoked, retention)
        .map_err(|_| DaemonError::Composition)?;
    let services = HostServices {
        inference: source,
        operations,
        agents,
    };
    let running = start_extensions(extensions, &services)
        .await
        .map_err(DaemonError::Extensions)?;
    let HostServices {
        inference,
        operations,
        agents: _,
    } = services;
    drop(inference);
    let Ok((ops, permits)) = operations.finish(permits) else {
        if let Some(running) = running {
            let _ = running.shutdown().await;
        }
        return Err(DaemonError::Composition);
    };
    Ok((ops, Box::new(permits), running, text))
}

fn prepare_services<S: Store, P>(
    supervisor: &Supervisor<S>,
    owner: &north_runtime::Owner,
    input: &mut ComposedInput,
    activation: Arc<crate::inference::Activation>,
    revoked: CancellationToken,
    provenance: Arc<crate::inference::provenance::Provenance>,
    compose: impl FnOnce(&Supervisor<S>) -> Result<(OperationRegistry, P), Box<dyn std::error::Error>>,
) -> Result<PreparedServices<S, P>, DaemonError<S::Error>> {
    let ops = compose(supervisor).map_err(|_| DaemonError::Composition)?;
    let text = input.text.take();
    let source = crate::inference::InferenceServices::new(
        std::mem::take(&mut input.bindings),
        input.default.take(),
        std::mem::take(&mut input.grants),
        supervisor.clone(),
        owner.clone(),
        crate::inference::InferenceLifetime {
            activation,
            revoked,
            provenance,
        },
    )
    .map_err(|_| DaemonError::Composition)?;
    Ok((ops, source, text))
}

async fn start_extensions(
    extensions: Option<ExtensionSetup>,
    source: &dyn north_extension_host::HostServiceSource,
) -> Result<Option<north_extension_host::RunningExtensions>, Box<dyn std::error::Error + Send + Sync>>
{
    let Some(setup) = extensions else {
        return Ok(None);
    };
    north_extension_host::initialize_all(setup.registrations, &setup.root, source)
        .await
        .map(Some)
        .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)
}

async fn finish_extensions<E: std::error::Error + 'static>(
    running: Option<north_extension_host::RunningExtensions>,
    outcome: Result<(), DaemonError<E>>,
) -> Result<(), DaemonError<E>> {
    let stopped = match running {
        Some(running) => running.shutdown().await,
        None => Ok(()),
    };
    match (outcome, stopped) {
        (Err(error), _) => Err(error),
        (Ok(()), Ok(())) => Ok(()),
        (Ok(()), Err(error)) => Err(DaemonError::Extensions(Box::new(error))),
    }
}

// Register synchronously before starting any owned daemon work. The
// returned future waits on receivers that are already subscribed.
pub(super) fn shutdown_signal() -> io::Result<impl Future<Output = ()> + Send> {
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
