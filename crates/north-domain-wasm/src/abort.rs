//! Propagates a browser `AbortSignal` into an async connect future.
use futures_channel::oneshot;
use futures_util::future::{Either, select};
use std::future::Future;
use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::AbortSignal;

/// Races `future` against `signal`. Dropping the returned future or completing
/// normally detaches the `"abort"` listener cleanly.
pub(super) async fn race_abort<F, T>(signal: Option<AbortSignal>, future: F) -> Option<T>
where
    F: Future<Output = T>,
{
    let Some(signal) = signal else {
        return Some(future.await);
    };
    if signal.aborted() {
        return None;
    }
    let (tx, rx) = oneshot::channel::<()>();
    let listener = Closure::once(move || {
        let _ = tx.send(());
    });
    let _ = signal.add_event_listener_with_callback("abort", listener.as_ref().unchecked_ref());
    let outcome = {
        let work = std::pin::pin!(future);
        let aborted = std::pin::pin!(rx);
        match select(work, aborted).await {
            Either::Left((value, _)) => Some(value),
            Either::Right(_) => None,
        }
    };
    let _ = signal.remove_event_listener_with_callback("abort", listener.as_ref().unchecked_ref());
    drop(listener);
    outcome
}
