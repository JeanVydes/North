//! Full cooperative stream projection test.
use super::*;

#[tokio::test]
async fn native_stream_is_projected_without_loss() -> Check {
    tokio::time::timeout(Duration::from_secs(5), check_full_stream()).await?
}

async fn check_full_stream() -> Check {
    let (projection, id, control) = settled_projection().await?;
    let mut events = Vec::new();
    let mut after = None;
    loop {
        let (position, event) = projected(&projection, &id, after.as_ref()).await?;
        let settled = matches!(
            &event,
            Event::Execution(payload)
                if matches!(
                    payload.observation,
                    ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled { .. })
                )
        );
        if matches!(
            event,
            Event::Message(Observed {
                value: NorthMessageEvent::Closed(_),
                ..
            })
        ) {
            assert!(
                position.as_str().ends_with(":closed"),
                "{}",
                position.as_str()
            );
        }
        if settled {
            assert!(
                position.as_str().ends_with(":done"),
                "{}",
                position.as_str()
            );
        }
        events.push(event);
        after = Some(position);
        if settled {
            break;
        }
    }
    assert_eq!(events.len(), 10, "{events:?}");
    assert!(matches!(
        &events[2],
        Event::Message(Observed {
            value: NorthMessageEvent::Opened(_),
            ..
        })
    ));
    assert!(matches!(
        &events[3],
        Event::Message(Observed {
            value: NorthMessageEvent::Stream(StreamEvent::TextStart { index: 0 }),
            ..
        })
    ));
    assert!(matches!(&events[4],
        Event::Message(Observed {
            value: NorthMessageEvent::Stream(StreamEvent::TextDelta { index: 0, text })
            ,
            ..
        }) if text.as_str() == "sample output"
    ));
    assert!(matches!(&events[5],
        Event::Usage(Observed { value, .. }) if value.input_tokens == Some(11)
    ));
    assert!(matches!(
        &events[6],
        Event::Message(Observed {
            value: NorthMessageEvent::Stream(StreamEvent::Finish(FinishReason::Length)),
            ..
        })
    ));
    assert!(matches!(&events[7],
        Event::Usage(Observed { value, .. }) if value.input_tokens == Some(13)
    ));
    assert!(matches!(
        &events[8],
        Event::Message(Observed {
            value: NorthMessageEvent::Closed(_),
            ..
        })
    ));
    assert_eq!(
        events[9],
        lifecycle(
            &id,
            ExecutionLifecycle::Settled {
                outcome: ExecutionOutcome::Completed { stop_reason: None },
            },
        )
    );
    assert_eq!(projection.next(&id, after.as_ref()).await?, None);
    assert_eq!(control.calls.load(Ordering::SeqCst), 1);
    Ok(())
}

async fn projected(
    projection: &Observations<Memory>,
    id: &ExecutionId,
    after: Option<&ObservationCursor>,
) -> Check<(ObservationCursor, Event<NorthDomain>)> {
    projection
        .next(id, after)
        .await?
        .ok_or_else(|| "missing projected event".into())
}

async fn settled_projection() -> Check<(Observations<Memory>, ExecutionId, Arc<model::Control>)> {
    let probe = model::probe()?;
    let control = Arc::clone(&probe.control);
    let id = ExecutionId::generate();
    let execution = execution_id(&id)?;
    let request = Submission::new(
        None,
        RequestKey::new("cooperative-observation")?,
        Fingerprint::new("exact")?,
        execution.clone(),
    );
    let owner = Owner::new(PrincipalId::new("reader")?, ScopeId::new("cooperative")?);
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let (supervisor, worker) =
        Supervisor::start(Memory::new(), &owner, one, one, stop.clone()).await?;
    let admitted = supervisor
        .submit(
            &owner,
            request,
            BoundModel::new(Arc::new(probe), [1; 32]),
            model::generation()?,
        )
        .await?;
    assert_eq!(admitted, execution);
    control.entered.notified().await;
    control.release.notify_one();

    let reader = supervisor.observations();
    let mut after = Cursor::new(0);
    loop {
        let (next, item) = reader
            .next(&owner, &execution, after)
            .await?
            .ok_or("missing terminal")?;
        if let Observation::Terminal(outcome) = item {
            assert_eq!(outcome, Outcome::Completed);
            break;
        }
        after = next;
    }
    stop.cancel();
    worker.await??;
    Ok((
        Observations::new(owner, reader, Arc::new(OperationGate::default())),
        id,
        control,
    ))
}
