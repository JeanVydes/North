//! Cancellation retains behavior capacity until the trusted body returns.
use super::{Check, DEADLINE, Memory, State, Store, Supervisor, owner, request};
use north_runtime::{
    Cursor, Observation, Outcome,
    supervisor::{SupervisionError, admit_settling_behavior},
};
use std::{convert::Infallible, num::NonZeroUsize};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn cancellation_waits_for_the_behavior_to_settle() -> Check {
    let user = owner("behavior-settlement")?;
    let work = request("first", "first", "first")?;
    let id = work.execution().clone();
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let db = Memory::default();
    let (runtime, worker) = Supervisor::start(db.clone(), &user, one, one, stop.clone()).await?;
    let result = tokio::time::timeout(DEADLINE, async {
        let (entered, running) = oneshot::channel();
        let (observed, cancelled) = oneshot::channel();
        let (release, held) = oneshot::channel();
        let (_, output) = admit_settling_behavior(&runtime, &user, work, |_, cancellation, _| {
            Ok::<_, Infallible>(async move {
                let _ = entered.send(());
                cancellation.await;
                let _ = observed.send(());
                let _ = held.await;
            })
        })
        .await?;
        running.await?;
        runtime.cancel(&user, &id).await?;
        cancelled.await?;
        assert_eq!(db.snapshot(&user, &id).await?.state(), State::Cancelling);
        let saturated = admit_settling_behavior(
            &runtime,
            &user,
            request("second", "second", "second")?,
            |_, _, _| Ok::<_, Infallible>(async {}),
        )
        .await;
        assert!(matches!(saturated, Err(SupervisionError::Limit)));
        release.send(()).map_err(|()| "body disappeared")?;
        assert!(output.ok_or("missing receiver")?.await.is_err());
        let (_, terminal) = runtime
            .observations()
            .next(&user, &id, Cursor::new(1))
            .await?
            .ok_or("missing terminal")?;
        assert_eq!(terminal, Observation::Terminal(Outcome::Indeterminate));
        Ok::<_, Box<dyn std::error::Error>>(())
    })
    .await;
    stop.cancel();
    tokio::time::timeout(DEADLINE, worker).await???;
    result?
}
