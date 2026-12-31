//! Draining owned daemon tasks and the bounded deadline.

use super::DaemonError;
use super::End;
use north_runtime::Store;
use north_runtime::supervisor::SupervisionError;
use std::io;
use std::{future::Future, time::Duration};
use tokio::{task, time};

type Draining<S> =
    std::pin::Pin<Box<dyn Future<Output = Result<(), DaemonError<<S as Store>::Error>>> + Send>>;

pub(super) async fn settle<E: std::error::Error + 'static>(
    drained: std::pin::Pin<Box<dyn Future<Output = Result<(), DaemonError<E>>> + Send>>,
) -> Result<(), DaemonError<E>> {
    let mut drained = drained;
    tokio::select! {
        result = &mut drained => result,
        () = time::sleep(Duration::from_secs(5)) => {
            eprintln!("northd: drain deadline exceeded; waiting for owned tasks");
            drained.await?;
            Err(DaemonError::Drain)
        }
    }
}

pub(super) fn drain<S: Store>(
    end: End<S::Error>,
    carrier: task::JoinHandle<io::Result<()>>,
    worker: task::JoinHandle<Result<(), SupervisionError<S::Error>>>,
    in_flight: tokio_util::task::TaskTracker,
) -> Draining<S> {
    Box::pin(async move {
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
    })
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
