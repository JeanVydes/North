//! Assert what was actually committed and replayed, not just which branch ran.
use super::{Check, Fixture, FixturePort, KEY, restart};
use crate::store::journal_fixture::{codec, events::Retention, sql};
use north_runtime::{Cursor, Outcome, Revision, State, Usage};
use raep_ports::{DurableSessionJournal, ObservationCursor};
use raep_types::{
    ContentPart, Envelope, ErrorCode, Event, ExecutionId, ExecutionLifecycle, ExecutionObservation,
    ExecutionObservationPayload, ExecutionOutcome, MessageEvent, MessageId, Observed, PartAdded,
    Response, SessionId, StandardErrorCode, StreamId,
};
use rusqlite::params;

pub(super) fn verify(
    trace: &[Envelope<Event>],
    session: &SessionId,
    id: &ExecutionId,
    after: bool,
) -> Check<StreamId> {
    let first = trace.first().ok_or("empty trace")?;
    let stream = &first.header.metadata.position.stream;
    let msg = MessageId::new(id.as_str())?;
    let execution = |observation| {
        Event::Execution(ExecutionObservationPayload {
            execution_id: id.clone(),
            observation: ExecutionObservation::Lifecycle(observation),
        })
    };
    let message = |value| {
        Event::Message(Observed {
            execution: id.clone(),
            value,
        })
    };
    let expected = [
        execution(ExecutionLifecycle::Admitted),
        execution(ExecutionLifecycle::Active),
        message(MessageEvent::Opened(msg.clone())),
        message(MessageEvent::PartAdded(PartAdded {
            message: msg.clone(),
            index: 0,
            part: ContentPart::Text("café ".into()),
        })),
        message(MessageEvent::Closed(msg)),
    ];
    assert_eq!(trace.len(), if after { 6 } else { 4 });
    for (frame, seq) in trace.iter().zip(1..=6) {
        let meta = &frame.header.metadata;
        assert_eq!(&meta.session, session);
        assert_eq!(&meta.position.stream, stream);
        assert_eq!(meta.position.sequence.get(), seq);
    }
    for (frame, item) in trace.iter().zip(expected) {
        assert_eq!(frame.message, item);
    }
    if after {
        verify_outcome(trace.last().ok_or("missing outcome")?, id);
    }
    Ok(stream.clone())
}

fn verify_outcome(frame: &Envelope<Event>, id: &ExecutionId) {
    assert!(matches!(&frame.message,
        Event::Execution(ExecutionObservationPayload {
            execution_id,
            observation: ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                outcome: ExecutionOutcome::Failed {
                    code: ErrorCode::Standard(StandardErrorCode::Indeterminate), retryable: false, ..
                }
            })
        }) if execution_id == id));
}

pub(super) async fn host(fixture: &Fixture, id: &ExecutionId, after: bool) -> Check {
    let id = north_runtime::ExecutionId::new(id.as_str())?;
    let state = fixture
        .supervisor
        .open_session_snapshot(&fixture.owner, &id)
        .await?;
    let (expected, position) = if after {
        (State::Terminal(Outcome::Indeterminate), 3)
    } else {
        (State::Active, 2)
    };
    assert_eq!(state.state(), expected);
    assert_eq!(state.revision(), Revision::new(position));
    assert_eq!(state.cursor(), Cursor::new(position));
    assert_eq!(state.usage(), Usage::new(None, None));
    Ok(())
}

pub(super) async fn store(
    port: &FixturePort,
    session: &SessionId,
    id: &ExecutionId,
    trace: &[Envelope<Event>],
    after: bool,
) -> Check {
    let (token, _) = restart::lease(port, session).await?;
    let pending = port.pending_work(session.as_str(), 8, token).await?;
    assert_eq!(pending.submissions, []);
    if after {
        assert_eq!(pending.executions, []);
    } else {
        let [entry] = pending.executions.as_slice() else {
            return Err("missing pending work".into());
        };
        assert_eq!(entry.key.invocation().as_str(), KEY);
        assert_eq!(&entry.execution_id, id);
        assert_eq!(
            entry.cursor.as_ref().map(ObservationCursor::as_str),
            Some("2:6")
        );
        assert_eq!(entry.last_lifecycle, Some(ExecutionLifecycle::Active));
    }
    let session = session.clone();
    let id = id.clone();
    let tail = port
        .work(move |journal| {
            journal.fenced(&session, token, |tx| {
                accepted(tx, journal.key(&session), &id)
            })?;
            journal.tail(&session, token, Retention::FULL)
        })
        .await?;
    assert_eq!(tail.high_water, if after { 6 } else { 4 });
    assert_eq!(tail.entries.len(), trace.len());
    let cursors = ["0:ready", "1:ready", "1:open", "2:6", "2:closed", "3:done"];
    for ((entry, delivered), cursor) in tail.entries.iter().zip(trace).zip(cursors) {
        assert_eq!(&entry.envelope, delivered);
        assert_eq!(entry.stream(), &tail.stream);
        assert_eq!(
            entry.cursor.as_ref().map(ObservationCursor::as_str),
            Some(cursor)
        );
    }
    Ok(())
}

fn accepted(
    tx: &rusqlite::Connection,
    key: [&str; 3],
    id: &ExecutionId,
) -> Result<(), raep_ports::DurableStorageError> {
    let [p, s, r] = key;
    let (op, bytes, count): (Vec<u8>, Vec<u8>, i64) = tx
        .query_row(
            "SELECT o.op_key,o.outcome,(SELECT count(*) FROM executions)
         FROM bridge_markers m JOIN operations o USING(principal,scope,session)
         JOIN executions e ON e.principal=m.principal AND e.scope=m.scope AND e.session=m.session
             AND e.request=m.request AND e.fingerprint=m.fingerprint AND e.execution=m.execution
         WHERE m.principal=? AND m.scope=? AND m.session=? AND m.execution=? AND m.invocation=?
         AND m.phase='consumed' AND o.fingerprint=m.raep_fingerprint
         AND o.kind='submission' AND o.state='terminal'",
            params![p, s, r, id.as_str(), KEY],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(|e| sql(&e))?;
    let op: raep_core::OperationKey = codec::decode_record(&op)?;
    let receipt: Response = codec::decode_record(&bytes)?;
    assert_eq!(op.invocation().as_str(), KEY);
    assert_eq!(count, 1);
    assert!(matches!(receipt, Response::Accepted(result) if &result.execution == id));
    Ok(())
}
