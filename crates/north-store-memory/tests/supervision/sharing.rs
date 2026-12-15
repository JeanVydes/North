use super::*;
use north_runtime::supervisor::behavior::Inference;

pub(super) fn native_events() -> [StreamEvent; 6] {
    let call_id = norte_core::CallId::new();
    [
        StreamEvent::TextStart { index: 0 },
        StreamEvent::TextDelta {
            index: 0,
            text: "27".into(),
        },
        StreamEvent::ToolCallStart {
            index: 1,
            name: "inspect".into(),
            call_id,
        },
        StreamEvent::ToolCallDelta {
            index: 1,
            call_id,
            name: None,
            arguments: "{}".into(),
        },
        StreamEvent::ToolCallDone { index: 1 },
        StreamEvent::Finish(FinishReason::ToolCalls),
    ]
}

// Consumer policy uses committed typed evidence, not a private copy of model output.
async fn evaluate(child: &Inference<Memory>) -> Option<Report> {
    let mut cursor = Cursor::new(0);
    let mut score = None;
    let mut inspect = false;
    while let Some((next, event)) = child.next(cursor).await.ok()? {
        cursor = next;
        if let Observation::Inference(native) = event {
            match *native {
                StreamEvent::TextDelta { text, .. } => score = text.parse::<u16>().ok(),
                StreamEvent::ToolCallStart { name, .. } => inspect = name == "inspect",
                _ => {}
            }
        }
    }
    if !inspect {
        return None;
    }
    Some(Report { score: score? })
}

#[tokio::test]
async fn consumers_share_one_permit_without_sharing_cancellation() -> Check {
    tokio::time::timeout(Duration::from_secs(5), overlap()).await?
}

async fn overlap() -> Check {
    let (owner, provider, calls) = fixture()?;
    let request = ModelRequest::new(provider.model.clone(), messages());
    let polled = Arc::new(Notify::new());
    let resume = Arc::new(Notify::new());
    let provider = Held(provider, polled.clone(), resume.clone());
    let stop = CancellationToken::new();
    let (runtime, worker) =
        Supervisor::start(Memory::new(), provider, &owner, ONE, ONE, stop.clone()).await?;
    let reader = runtime.observations();
    let active = ticket("active-child")?;
    let active_id = active.execution().clone();
    let first = request.clone();
    let a = admit(&runtime, &owner, ticket("a")?, move |child| {
        Box::pin(async move {
            child.infer(active, first).await.ok()?;
            Some(Report { score: 0 })
        })
    })
    .await?;
    polled.notified().await;

    let (blocked, wait) = oneshot::channel();
    let (released, ready) = oneshot::channel();
    let pending = ticket("pending-child")?;
    let pending_id = pending.execution().clone();
    let b = admit(&runtime, &owner, ticket("b")?, move |child| {
        Box::pin(async move {
            assert!(matches!(
                child.infer(pending.clone(), request.clone()).await,
                Err(SupervisionError::Limit)
            ));
            blocked.send(()).ok()?;
            // The consumer, not the dispatcher, decides to retry a definite rejection.
            ready.await.ok()?;
            if child.infer(pending, request).await.ok()? != Outcome::Completed {
                return None;
            }
            evaluate(child).await
        })
    })
    .await?;
    wait.await?;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(matches!(
        reader.next(&owner, &pending_id, Cursor::new(0)).await,
        Err(SupervisionError::Missing)
    ));
    assert!(matches!(
        admit(&runtime, &owner, ticket("overflow")?, |_| Box::pin(async {
            Some(Report { score: 0 })
        }))
        .await,
        Err(SupervisionError::Limit)
    ));
    runtime.cancel(&owner, &a).await?;
    assert_eq!(terminal(&reader, &owner, &a).await?, Outcome::Indeterminate);
    assert_eq!(
        terminal(&reader, &owner, &active_id).await?,
        Outcome::Indeterminate
    );
    released.send(()).map_err(|()| "sibling cancelled")?;
    polled.notified().await;
    resume.notify_one();
    assert_eq!(terminal(&reader, &owner, &b).await?, Outcome::Completed);
    assert_eq!(
        terminal(&reader, &owner, &pending_id).await?,
        Outcome::Completed
    );
    assert_eq!(
        result(&reader, &owner, &b).await?,
        Some(Report { score: 27 })
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    stop.cancel();
    worker.await??;
    Ok(())
}
