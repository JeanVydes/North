use super::*;
use north_runtime::supervisor::behavior::{Report, admit, result};
use tokio::sync::{Notify, oneshot};

#[path = "sharing.rs"]
mod sharing;

const ONE: NonZeroUsize = NonZeroUsize::MIN;

fn ticket(name: &str) -> Check<Submission> {
    Ok(Submission::new(
        None,
        RequestKey::new(name)?,
        Fingerprint::new(name)?,
        ExecutionId::new(name)?,
    ))
}

async fn terminal(
    reader: &ObservationReader<Memory>,
    owner: &Owner,
    id: &ExecutionId,
) -> Check<Outcome> {
    let mut cursor = Cursor::new(0);
    while let Some((next, event)) = reader.next(owner, id, cursor).await? {
        if let Observation::Terminal(outcome) = event {
            return Ok(outcome);
        }
        cursor = next;
    }
    Err("missing terminal".into())
}

#[tokio::test]
async fn bounded_consumer_probe() -> Check {
    tokio::time::timeout(Duration::from_secs(5), async {
        full_table().await?;
        independent(false).await?;
        independent(true).await?;
        sequential(1).await?;
        sequential(2).await?;
        cancel_owned(false).await?;
        cancel_owned(true).await?;
        Ok(())
    })
    .await?
}

async fn independent(replay: bool) -> Check {
    let (owner, provider, calls) = fixture()?;
    let stop = CancellationToken::new();
    let request = ModelRequest::new(provider.model.clone(), messages());
    let opened = Arc::new(Notify::new());
    let finish = Arc::new(Notify::new());
    let provider = Held(provider, opened.clone(), finish.clone());
    let (runtime, worker) =
        Supervisor::start(Memory::new(), provider, &owner, ONE, ONE, stop.clone()).await?;
    let origin = runtime
        .submit(&owner, ticket("origin")?, request.clone())
        .await?;
    opened.notified().await;
    let original = ticket("origin")?;
    let (release, wait) = oneshot::channel();
    let (checked, ready) = oneshot::channel();
    let reader = runtime.observations();
    let issuer = runtime.clone();
    let scope = owner.clone();
    let ticket_a = ticket("independent")?;
    let id = tokio::spawn(async move {
        admit(&issuer, &scope, ticket_a, move |child| {
            Box::pin(async move {
                if replay {
                    assert!(matches!(
                        child.infer(original, request).await,
                        Err(SupervisionError::Conflict)
                    ));
                    assert!(matches!(
                        child.next(Cursor::new(0)).await,
                        Err(SupervisionError::Missing)
                    ));
                }
                checked.send(()).ok()?;
                wait.await.ok()?;
                Some(Report { score: 42 })
            })
        })
        .await
    })
    .await??;
    assert_eq!(
        reader
            .next(&owner, &id, Cursor::new(0))
            .await?
            .ok_or("no start")?
            .1,
        Observation::Started
    );
    ready.await?;
    if replay {
        runtime.cancel(&owner, &id).await?;
        assert_eq!(
            terminal(&reader, &owner, &id).await?,
            Outcome::Indeterminate
        );
    }
    finish.notify_one();
    assert_ne!(id, origin);
    assert_eq!(
        terminal(&reader, &owner, &origin).await?,
        Outcome::Completed
    );
    assert_eq!(result(&reader, &owner, &id).await?, None);
    if replay {
        stop.cancel();
        worker.await??;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        return Ok(());
    }
    release.send(()).map_err(|()| "work lost")?;
    assert_eq!(terminal(&reader, &owner, &id).await?, Outcome::Completed);
    let outsider = Owner::new(PrincipalId::new("other")?, ScopeId::new("local")?);
    assert!(matches!(
        result(&reader, &outsider, &id).await,
        Err(SupervisionError::Missing)
    ));
    assert!(matches!(
        reader.next(&outsider, &id, Cursor::new(0)).await,
        Err(SupervisionError::Missing)
    ));
    stop.cancel();
    worker.await??;
    assert_eq!(
        result(&reader, &owner, &id).await?,
        Some(Report { score: 42 })
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    Ok(())
}

async fn sequential(count: u16) -> Check {
    let (owner, provider, calls) = fixture()?;
    let model = provider.model.clone();
    let stop = CancellationToken::new();
    let (runtime, worker) =
        Supervisor::start(Memory::new(), provider, &owner, ONE, ONE, stop.clone()).await?;
    let first = ticket("first")?;
    let second = ticket("second")?;
    let id = admit(&runtime, &owner, ticket("parent")?, move |child| {
        Box::pin(async move {
            let a = child
                .infer(first, ModelRequest::new(model.clone(), messages()))
                .await
                .ok()?;
            if a != Outcome::Completed {
                return None;
            }
            if count == 2 {
                let b = child
                    .infer(
                        second,
                        ModelRequest::new(model, vec![Message::user("follow up after length")]),
                    )
                    .await
                    .ok()?;
                if b != Outcome::Completed {
                    return None;
                }
            }
            Some(Report {
                score: count.saturating_mul(10),
            })
        })
    })
    .await?;
    let reader = runtime.observations();
    assert_eq!(terminal(&reader, &owner, &id).await?, Outcome::Completed);
    assert_eq!(
        result(&reader, &owner, &id).await?,
        Some(Report {
            score: count.saturating_mul(10)
        })
    );
    stop.cancel();
    worker.await??;
    assert_eq!(calls.load(Ordering::SeqCst), usize::from(count));
    Ok(())
}

struct Held(Provider, Arc<Notify>, Arc<Notify>);

#[async_trait::async_trait]
impl Model for Held {
    fn reference(&self) -> &ModelRef {
        self.0.reference()
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        self.0.capabilities()
    }
    fn continuity(&self) -> &dyn ContinuityAdapter {
        self.0.continuity()
    }
    async fn stream(&self, _: ModelRequest) -> norte_core::Result<ModelStream> {
        self.0.calls.fetch_add(1, Ordering::SeqCst);
        self.1.notify_one();
        self.2.notified().await;
        Ok(Box::pin(futures_util::stream::iter(
            sharing::native_events().into_iter().map(Ok),
        )))
    }
}

async fn cancel_owned(shutdown: bool) -> Check {
    let (owner, provider, calls) = fixture()?;
    let request = ModelRequest::new(provider.model.clone(), messages());
    let stop = CancellationToken::new();
    let polled = Arc::new(Notify::new());
    let provider = Held(provider, polled.clone(), Arc::new(Notify::new()));
    let (runtime, worker) =
        Supervisor::start(Memory::new(), provider, &owner, ONE, ONE, stop.clone()).await?;
    let child_request = ticket("owned")?;
    let child_id = child_request.execution().clone();
    let parent = admit(&runtime, &owner, ticket("parent")?, move |child| {
        Box::pin(async move {
            child.infer(child_request, request).await.ok()?;
            Some(Report { score: 1 })
        })
    })
    .await?;
    let reader = runtime.observations();
    polled.notified().await;
    if shutdown {
        stop.cancel();
    } else {
        runtime.cancel(&owner, &parent).await?;
    }
    assert_eq!(
        terminal(&reader, &owner, &parent).await?,
        Outcome::Indeterminate
    );
    assert_eq!(
        terminal(&reader, &owner, &child_id).await?,
        Outcome::Indeterminate
    );
    assert_eq!(result(&reader, &owner, &parent).await?, None);
    stop.cancel();
    worker.await??;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    Ok(())
}

async fn full_table() -> Check {
    let (owner, provider, calls) = fixture()?;
    let stop = CancellationToken::new();
    let (runtime, worker) =
        Supervisor::start(Memory::new(), provider, &owner, ONE, ONE, stop.clone()).await?;
    let reader = runtime.observations();
    for score in 0..128 {
        let id = admit(
            &runtime,
            &owner,
            ticket(&format!("item-{score}"))?,
            move |_| Box::pin(async move { Some(Report { score }) }),
        )
        .await?;
        assert_eq!(terminal(&reader, &owner, &id).await?, Outcome::Completed);
    }
    assert!(matches!(
        admit(&runtime, &owner, ticket("full")?, |_| Box::pin(async {
            None
        }))
        .await,
        Err(SupervisionError::Limit)
    ));
    let first = ExecutionId::new("item-0")?;
    assert_eq!(
        result(&reader, &owner, &first).await?,
        Some(Report { score: 0 })
    );
    stop.cancel();
    worker.await??;
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    Ok(())
}

#[path = "remote.rs"]
mod remote;

#[path = "capability.rs"]
mod capability;

#[path = "continuation.rs"]
mod continuation;
