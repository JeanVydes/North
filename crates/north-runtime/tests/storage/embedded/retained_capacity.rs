//! Only an explicit, noncommitting result-capacity rejection permits settlement.
use super::*;
use crate::ResultRejection;
use north_runtime::{ResultContract, supervisor::admit_behavior};
use std::{convert::Infallible, num::NonZeroU64};
use tokio::task::JoinHandle;

#[tokio::test]
async fn retained_capacity_settles_without_a_second_attempt() -> Check {
    tokio::time::timeout(DEADLINE, exercise(ResultRejection::Capacity)).await?
}

#[tokio::test]
async fn unclassified_limit_does_not_invent_a_terminal_state() -> Check {
    tokio::time::timeout(DEADLINE, exercise(ResultRejection::OtherLimit)).await?
}

async fn exercise(rejection: ResultRejection) -> Check {
    let store = Memory::reject_retained_result(rejection);
    let owner = owner("retained")?;
    let intent = request("retained", "fixture:once:v1", "once")?;
    let id = intent.execution().clone();
    let capacity = NonZeroUsize::MIN;
    let stop = CancellationToken::new();
    let (supervisor, worker) =
        Supervisor::start(store.clone(), &owner, capacity, capacity, stop.clone()).await?;
    let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let entered = starts.clone();
    let contract = ResultContract::new("fixture.once:v1")?;
    let (receipt, value) = admit_behavior(&supervisor, &owner, intent.clone(), |_, _, scope| {
        let result = scope.retain_result(contract, NonZeroU64::MAX)?;
        Ok::<_, SupervisionError<Infallible>>(async move {
            entered.fetch_add(1, Ordering::SeqCst);
            result.stage(Box::new([1])).ok()
        })
    })
    .await?;
    assert_eq!(receipt, Admission::Fresh(id.clone()));
    assert!(value.ok_or("missing transient receiver")?.await.is_err());
    let (receipt, no_value) = admit_behavior(&supervisor, &owner, intent, |_, _, _| {
        Err::<std::future::Ready<Option<()>>, ()>(())
    })
    .await?;
    assert_eq!(receipt, Admission::Replay(id.clone()));
    assert!(no_value.is_none());
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    stop.cancel();
    assert_outcome(store, &owner, &id, rejection, worker).await
}

async fn assert_outcome(
    store: Memory,
    owner: &Owner,
    id: &ExecutionId,
    rejection: ResultRejection,
    worker: JoinHandle<Result<(), SupervisionError<Infallible>>>,
) -> Check {
    let stopped = worker.await?;
    let state = store.snapshot(owner, id).await?.state();
    let event = store.next(owner, id, Cursor::new(1)).await?;
    match rejection {
        ResultRejection::Capacity => {
            stopped?;
            assert_eq!(state, State::Terminal(Outcome::Indeterminate));
            assert!(matches!(
                event,
                Some((_, Observation::Terminal(Outcome::Indeterminate)))
            ));
        }
        ResultRejection::OtherLimit => {
            assert!(matches!(stopped, Err(SupervisionError::Limit)));
            assert_eq!(state, State::Active);
            assert!(event.is_none());
        }
    }
    Ok(())
}
