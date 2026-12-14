//! Executes one admission without depending on any observer.

use north_runtime::{Change, Delta, ExecutionId, Outcome, Owner, Prompt, State, Store, Usage};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

use super::{Shared, Supervised, SupervisionError};
use crate::provider::{Provider, ProviderError, ProviderObservation};

pub(super) async fn run(
    shared: &Arc<Shared>,
    provider: &Provider,
    owner: &Owner,
    id: &ExecutionId,
    prompt: Prompt,
    stop: &CancellationToken,
) -> Supervised<()> {
    if !begin(shared, owner, id, stop).await? {
        return Ok(());
    }
    // A durable intent is not evidence that the provider future was polled.
    // If shutdown won here, record a known no-send instead of beginning I/O.
    if stop.is_cancelled() {
        return settle(shared, owner, id, (Outcome::Cancelled, Usage::default())).await;
    }
    let usage = Arc::new(Mutex::new(Usage::default()));
    let (observer, caller, target, seen) = (
        Arc::clone(shared),
        owner.clone(),
        id.clone(),
        Arc::clone(&usage),
    );
    let result = tokio::select! {
        biased;
        event = provider.infer(prompt.as_str(), move |observation| {
            let (observer, caller, target, seen) =
                (Arc::clone(&observer), caller.clone(), target.clone(), Arc::clone(&seen));
            async move {
                match observation {
                    ProviderObservation::Text(text) => append(&observer, caller, target, text).await,
                    ProviderObservation::Usage(snapshot) => {
                        *seen.lock().map_err(|_| ProviderError::Observation(Box::new(SupervisionError::Unknown)))? = snapshot;
                        Ok(())
                    }
                }
            }
        }) => event.ok(),
        () = stop.cancelled() => None,
    };
    let result = if let Some(result) = result {
        let outcome = match result.finish {
            norte::FinishReason::Stop => Outcome::Completed,
            norte::FinishReason::Length
            | norte::FinishReason::ContentFilter
            | norte::FinishReason::Refusal
            | norte::FinishReason::ToolCalls => Outcome::Failed,
            _ => Outcome::Indeterminate,
        };
        (outcome, result.usage)
    } else {
        let last = *usage.lock().map_err(|_| SupervisionError::Unknown)?;
        (Outcome::Indeterminate, last)
    };
    settle(shared, owner, id, result).await
}

pub(super) async fn begin(
    shared: &Arc<Shared>,
    owner: &Owner,
    id: &ExecutionId,
    stop: &CancellationToken,
) -> Supervised<bool> {
    let (caller, target, stop) = (owner.clone(), id.clone(), stop.clone());
    let permit = shared
        .access(move |store| {
            let current = store.snapshot(&caller, &target)?;
            if current.state() != State::Admitted {
                return Ok(false);
            }
            let cancelled = stop.is_cancelled();
            let action = if cancelled {
                Change::Cancel
            } else {
                Change::Start
            };
            store.change(&caller, &target, current.revision(), action)?;
            Ok(!cancelled)
        })
        .await;
    shared.changed.notify_waiters();
    match permit {
        Err(SupervisionError::Conflict) => Ok(false),
        result => result,
    }
}

async fn append(
    shared: &Arc<Shared>,
    owner: Owner,
    id: ExecutionId,
    text: String,
) -> Result<(), ProviderError> {
    let text = Delta::new(text).map_err(|error| ProviderError::Observation(Box::new(error)))?;
    shared
        .access(move |store| {
            let current = store.snapshot(&owner, &id)?;
            store.change(&owner, &id, current.revision(), Change::Append(text))
        })
        .await
        .map_err(|error| ProviderError::Observation(Box::new(error)))?;
    shared.changed.notify_waiters();
    Ok(())
}

async fn settle(
    shared: &Arc<Shared>,
    owner: &Owner,
    id: &ExecutionId,
    result: (Outcome, Usage),
) -> Supervised<()> {
    let (owner, id) = (owner.clone(), id.clone());
    shared
        .access(move |store| {
            for _ in 0..3 {
                let current = store.snapshot(&owner, &id)?;
                match store.change(
                    &owner,
                    &id,
                    current.revision(),
                    Change::Settle(result.0, result.1),
                ) {
                    Ok(_) => return Ok(()),
                    Err(north_runtime::StoreError::Conflict) => (),
                    Err(error) => return Err(error),
                }
            }
            Err(north_runtime::StoreError::Conflict)
        })
        .await?;
    shared.changed.notify_waiters();
    Ok(())
}
