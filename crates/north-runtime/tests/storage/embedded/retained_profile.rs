//! The public Store client can choose a finite profile wider than production Memory.
use super::*;
use crate::fixture::RETAINED_BYTES;
use north_runtime::{
    ResultContract, ResultTtl, RetainedStatus, RetentionPolicy, supervisor::admit_behavior,
};
use std::sync::atomic::AtomicUsize;

#[tokio::test]
async fn embedded_result_profile_is_not_a_runtime_limit() -> Check {
    tokio::time::timeout(DEADLINE, wider_fixture()).await?
}

async fn wider_fixture() -> Check {
    let db = Memory::default();
    let user = owner("wide-fixture")?;
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let (runtime, worker) = Supervisor::start(db.clone(), &user, one, one, stop.clone()).await?;
    let policy = RetentionPolicy::new(
        ResultContract::new("fixed", std::num::NonZeroU32::MIN)?,
        ResultTtl::new(60_000)?,
        RETAINED_BYTES,
    );
    let work = request("result", "intent", "original")?.with_retention(policy.clone());
    let wider = RetentionPolicy::new(
        policy.contract().clone(),
        policy.ttl(),
        RETAINED_BYTES.saturating_add(1),
    );
    let changed = work.clone().with_retention(wider);
    let calls = Arc::new(AtomicUsize::new(0));
    assert!(matches!(
        admit_behavior(&runtime, &user, changed.clone(), count_binding(&calls)).await,
        Err(SupervisionError::Limit)
    ));
    assert_eq!(db.receipt(&user, &changed).await?, None);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_retained_replay(&runtime, &user, &work, changed, &calls).await?;
    stop.cancel();
    worker.await??;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    Ok(())
}

async fn assert_retained_replay(
    runtime: &Supervisor<Memory>,
    user: &Owner,
    work: &Submission,
    changed: Submission,
    calls: &Arc<AtomicUsize>,
) -> Check {
    let fresh = Arc::clone(calls);
    let (receipt, transient) = admit_behavior(runtime, user, work.clone(), move |_, _, scope| {
        fresh.fetch_add(1, Ordering::SeqCst);
        let port = scope.retain_result()?;
        Ok::<_, SupervisionError<std::convert::Infallible>>(async move {
            let encoded_len = RETAINED_BYTES.get();
            assert_eq!(port.max_encoded_bytes(), RETAINED_BYTES);
            encoded_len <= port.max_encoded_bytes().get()
                && port
                    .stage(vec![7_u8; encoded_len].into_boxed_slice())
                    .is_ok()
        })
    })
    .await?;
    let id = work.execution();
    assert_eq!(receipt, Admission::Fresh(id.clone()));
    assert!(transient.ok_or("fresh result missing")?.await?);
    let reader =
        runtime.retained_result_reader(user, None, id.clone(), CancellationToken::new())?;
    let ready = reader.read().await?;
    let RetainedStatus::Ready(value) = &ready else {
        return Err("missing wide retained result".into());
    };
    assert_eq!(value.bytes().len(), RETAINED_BYTES.get());
    assert!(value.bytes().iter().all(|byte| *byte == 7));
    assert!(matches!(
        admit_behavior(runtime, user, changed, count_binding(calls)).await,
        Err(SupervisionError::Conflict)
    ));
    let (receipt, replay) =
        admit_behavior(runtime, user, work.clone(), count_binding(calls)).await?;
    assert_eq!(receipt, Admission::Replay(id.clone()));
    assert!(replay.is_none());
    assert_eq!(reader.read().await?, ready);
    Ok(())
}

fn count_binding(
    calls: &Arc<AtomicUsize>,
) -> impl FnOnce(
    ExecutionId,
    tokio_util::sync::WaitForCancellationFutureOwned,
    north_runtime::supervisor::ParentScope<'_, Memory>,
) -> Result<std::future::Ready<()>, ()>
+ Send
+ 'static {
    let counter = Arc::clone(calls);
    move |_, _, _| {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(std::future::ready(()))
    }
}
