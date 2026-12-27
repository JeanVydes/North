//! Propagates a browser `AbortSignal` into an async connect future.
use futures_channel::oneshot;
use futures_util::future::{Either, select};
use std::future::Future;
use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::AbortSignal;

/// Failure returned when racing a connect future against an `AbortSignal`.
pub(super) enum AbortRaceError {
    /// The caller's `AbortSignal` fired or was already aborted.
    Aborted,
    /// Registering or removing the `"abort"` event listener failed.
    Listener(String),
}

/// Races `future` against `signal`. Dropping the returned future or completing
/// normally detaches the `"abort"` listener cleanly.
pub(super) async fn race_abort<F, T>(
    signal: Option<AbortSignal>,
    future: F,
) -> Result<T, AbortRaceError>
where
    F: Future<Output = T>,
{
    let Some(signal) = signal else {
        return Ok(future.await);
    };
    if signal.aborted() {
        return Err(AbortRaceError::Aborted);
    }
    let (tx, rx) = oneshot::channel::<()>();
    let listener = Closure::once(move || {
        let _ = tx.send(());
    });
    signal
        .add_event_listener_with_callback("abort", listener.as_ref().unchecked_ref())
        .map_err(|err| AbortRaceError::Listener(format!("add abort listener failed: {err:?}")))?;
    let outcome = {
        let work = std::pin::pin!(future);
        let aborted = std::pin::pin!(rx);
        match select(work, aborted).await {
            Either::Left((value, _)) => Ok(value),
            Either::Right(_) => Err(AbortRaceError::Aborted),
        }
    };
    let remove =
        signal.remove_event_listener_with_callback("abort", listener.as_ref().unchecked_ref());
    drop(listener);
    remove.map_err(|err| {
        AbortRaceError::Listener(format!("remove abort listener failed: {err:?}"))
    })?;
    outcome
}
