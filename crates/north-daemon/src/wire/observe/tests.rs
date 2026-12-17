//! Regression oracles for the narrow text projection.

use super::*;
use north_runtime::{
    Fingerprint, PrincipalId, RequestKey, ScopeId, Submission,
    supervisor::{BoundModel, Supervisor},
};
use north_store_memory::Memory;
use std::{
    num::NonZeroUsize,
    sync::atomic::Ordering,
    task::{Context, Waker},
    time::Duration,
};
use tokio::task::coop;
use tokio_util::sync::CancellationToken;

#[path = "../../../tests/supervision_parity/model.rs"]
mod model;

type Check<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn text(text: &str) -> Observation {
    Observation::Inference(Box::new(StreamEvent::TextDelta {
        index: 0,
        text: text.into(),
    }))
}

fn ready() -> Position {
    Position {
        cursor: Cursor::new(1),
        progress: Progress::BeforeText,
    }
}

#[test]
fn observation_replay_preserves_message_identity_and_utf8_offsets()
-> Result<(), Box<dyn std::error::Error>> {
    let id = ExecutionId::generate();
    let first = text("é");
    let (opened, event) = ready()
        .project(&id, Cursor::new(2), first.clone())?
        .ok_or("missing opening")?;
    assert!(matches!(
        event,
        Event::Message(Observed {
            value: MessageEvent::Opened(_),
            ..
        })
    ));
    let (added, part) = Position::decode(&opened)?
        .project(&id, Cursor::new(2), first.clone())?
        .ok_or("missing part")?;
    assert_eq!(
        Position::decode(&opened)?.project(&id, Cursor::new(2), first)?,
        Some((added.clone(), part))
    );
    let (_, event) = Position::decode(&added)?
        .project(&id, Cursor::new(3), text("!"))?
        .ok_or("missing delta")?;
    assert!(matches!(
        event,
        Event::Message(Observed {
            value: MessageEvent::PartDelta(PartDelta { offset: 2, .. }),
            ..
        })
    ));
    Ok(())
}

#[test]
fn uncertain_settlement_is_not_a_retryable_failure() -> Result<(), RuntimeError> {
    let id = ExecutionId::generate();
    let last_text = Position {
        cursor: Cursor::new(2),
        progress: Progress::Appending(NonZeroU64::MIN),
    };
    let terminal = Observation::Terminal(Outcome::Indeterminate);
    let (closed, event) = last_text
        .project(&id, Cursor::new(3), terminal.clone())?
        .ok_or(RuntimeError::InvalidIdentifier)?;
    assert!(matches!(
        event,
        Event::Message(Observed {
            value: MessageEvent::Closed(_),
            ..
        })
    ));
    let (_, settlement) = Position::decode(&closed)?
        .project(&id, Cursor::new(3), terminal)?
        .ok_or(RuntimeError::InvalidIdentifier)?;
    assert!(matches!(
        settlement,
        Event::Execution(ExecutionObservationPayload {
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                outcome: ExecutionOutcome::Failed {
                    code: ErrorCode::Standard(StandardErrorCode::Indeterminate),
                    retryable: false,
                    ..
                }
            }),
            ..
        })
    ));
    Ok(())
}

#[tokio::test]
async fn hidden_observations_yield_without_consuming_the_cursor() -> Check {
    tokio::time::timeout(Duration::from_secs(5), check_cooperation()).await?
}

async fn check_cooperation() -> Check {
    let (projection, id, control) = settled_projection().await?;
    let mut after = None;
    let last_text = loop {
        let (position, event) = projected(&projection, &id, after.as_ref()).await?;
        if matches!(
            event,
            Event::Message(Observed {
                value: MessageEvent::PartAdded(_),
                ..
            })
        ) {
            break position;
        }
        after = Some(position);
    };

    let mut waiting = projection.next(&id, Some(&last_text));
    while coop::has_budget_remaining() {
        coop::consume_budget().await;
    }
    assert!(
        waiting
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending(),
        "reading committed hidden observations must respect exhausted budget"
    );
    drop(waiting);

    let (closed, event) = projected(&projection, &id, Some(&last_text)).await?;
    assert_eq!(closed.as_str(), "6:closed");
    assert_eq!(event, visible(&id, MessageEvent::Closed(message_id(&id)?)));
    let (terminal, event) = projected(&projection, &id, Some(&closed)).await?;
    assert_eq!(terminal.as_str(), "7:done");
    assert_eq!(
        event,
        lifecycle(
            &id,
            ExecutionLifecycle::Settled {
                outcome: ExecutionOutcome::Completed { stop_reason: None },
            },
        )
    );
    assert_eq!(projection.next(&id, Some(&terminal)).await?, None);
    assert_eq!(control.calls.load(Ordering::SeqCst), 1);
    Ok(())
}

async fn projected(
    projection: &Observations<Memory>,
    id: &ExecutionId,
    after: Option<&ObservationCursor>,
) -> Check<(ObservationCursor, Event)> {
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
