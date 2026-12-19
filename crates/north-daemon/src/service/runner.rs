//! The embeddable daemon entry point and its supervision binding.

#[allow(
    clippy::wildcard_imports,
    reason = "module split keeps the parent scope explicit"
)]
use super::*;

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
            north_selection::BindingAlias::new("text")?,
            std::collections::BTreeMap::from([(
                north_selection::BindingAlias::new("text")?,
                BoundModel::new(Arc::new(provider), binding_fingerprint),
            )]),
        )),
        shutdown,
        compose,
    )
    .await?;
    Ok(())
}

pub(super) async fn serve_bound<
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
