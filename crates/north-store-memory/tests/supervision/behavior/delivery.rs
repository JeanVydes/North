//! Behavior completion releases admission capacity before waking its result consumer.
use super::*;
use std::{
    future::Future,
    pin::Pin,
    sync::Mutex,
    task::{Context, Wake, Waker},
};

type Attempt<F> = Result<Pin<Box<F>>, <F as Future>::Output>;

struct FirstPoll<F: Future> {
    next: Pin<Box<F>>,
    report: oneshot::Sender<Attempt<F>>,
}

struct AtDelivery<F: Future>(Mutex<Option<FirstPoll<F>>>);

impl<F: Future + Send> Wake for AtDelivery<F>
where
    F::Output: Send,
{
    fn wake(self: Arc<Self>) {
        let Some(FirstPoll { mut next, report }) =
            self.0.lock().ok().and_then(|mut probe| probe.take())
        else {
            return;
        };
        let attempt = match next.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            std::task::Poll::Pending => Ok(next),
            std::task::Poll::Ready(settled) => Err(settled),
        };
        let _ = report.send(attempt);
    }
}

#[tokio::test]
async fn behavior_delivery_releases_the_only_slot_before_waking() -> Check {
    let owner = Owner::new(PrincipalId::new("consumer")?, ScopeId::new("local")?);
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let (runtime, worker) =
        Supervisor::start(Memory::new(), &owner, one, one, stop.clone()).await?;
    let result = tokio::time::timeout(Duration::from_secs(5), follow_up(&runtime, &owner)).await;
    stop.cancel();
    tokio::time::timeout(Duration::from_secs(5), worker).await???;
    result?
}

async fn follow_up(runtime: &Supervisor<Memory>, owner: &Owner) -> Check {
    let first = intent("first", BEHAVIOR, "first")?;
    let id = first.execution().clone();
    let (release, work) = oneshot::channel();
    let (receipt, output) =
        admit_behavior(runtime, owner, first, |_, _, _| Ok::<_, Fault>(work)).await?;
    assert_eq!(receipt, Admission::Fresh(id.clone()));

    let next = intent("follow-up", BEHAVIOR, "second")?;
    let next_id = next.execution().clone();
    let (host, who) = (runtime.clone(), owner.clone());
    let next = Box::pin(async move {
        admit_behavior(&host, &who, next, |_, _, _| {
            Ok::<_, Fault>(std::future::ready(42_u16))
        })
        .await
    });
    let (report, attempt) = oneshot::channel();
    let wake = Waker::from(Arc::new(AtDelivery(Mutex::new(Some(FirstPoll {
        next,
        report,
    })))));
    let mut output = std::pin::pin!(output.ok_or("missing first result receiver")?);
    assert!(
        output
            .as_mut()
            .poll(&mut Context::from_waker(&wake))
            .is_pending()
    );

    // Poll admission inside the result receiver's wake, not on a later
    // retry or after a delay that lets the previous worker release its slot.
    release.send(41_u16).map_err(|_| "first work lost")?;
    let (receipt, next_result) = match attempt.await? {
        Ok(waiting) => waiting.await?,
        Err(completed) => completed?,
    };
    assert_eq!(output.await??, 41);
    assert_eq!(receipt, Admission::Fresh(next_id));
    assert_eq!(
        next_result.ok_or("missing next result receiver")?.await?,
        42
    );
    assert_lifecycle(&runtime.observations(), owner, &id, Outcome::Completed).await
}
