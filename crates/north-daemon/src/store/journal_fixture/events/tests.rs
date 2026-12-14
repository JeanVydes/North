//! Application-independent witnesses for transaction boundaries, using
//! actual RAEP envelopes. Only the original acceptance is seeded.

use super::*;
use north_runtime::{Owner, PrincipalId, ScopeId};
use raep_core::OperationKey;
use raep_ports::{ObservationCursor, PendingExecution};
use raep_types::{
    Envelope, Event, EventPosition, ExecutionId, ExecutionLifecycle as Phase, ExecutionObservation,
    ExecutionObservationPayload, ExecutionOutcome, FrameId, InvocationId, Principal, ResourceRef,
    StreamPosition, SubjectId,
};
use std::{error::Error, path::Path};

type Check<T = ()> = Result<T, Box<dyn Error>>;

const FULL: Retention = Retention {
    count: MAX_EVENTS,
    bytes: MAX_BYTES,
};

struct Case {
    db: Journal,
    id: SessionId,
    stream: StreamId,
    token: u64,
    receipt: PendingExecution,
}

fn open(path: &Path) -> Check<Journal> {
    Ok(Journal::open(
        path,
        Owner::new(PrincipalId::new("local")?, ScopeId::new("test")?),
    )?)
}

impl Case {
    fn seeded(path: &Path) -> Check<Self> {
        let db = open(path)?;
        let id = SessionId::generate();
        let token = db.acquire(id.as_str(), "first", 90)?.fencing_token;
        let stream = db.stream(id.as_str(), token)?;
        let receipt = PendingExecution {
            contract: None,
            execution_id: ExecutionId::generate(),
            key: OperationKey::new(
                Principal {
                    subject: SubjectId::generate(),
                    tenant: None,
                },
                ResourceRef::Session(id.clone()),
                InvocationId::generate(),
            ),
            cursor: None,
            last_lifecycle: None,
            output_cursor: None,
        };
        db.fenced(&id, token, |tx| pending::insert(tx, db.key(&id), &receipt))?;
        Ok(Self {
            db,
            id,
            stream,
            token,
            receipt,
        })
    }

    fn entry(&self, n: u64, phase: Phase) -> Check<JournalEntry> {
        let event = Event::Execution(ExecutionObservationPayload {
            execution_id: self.receipt.execution_id.clone(),
            observation: ExecutionObservation::Lifecycle(phase),
        });
        let position = StreamPosition {
            stream: self.stream.clone(),
            sequence: Sequence::new(n).ok_or("sequence")?,
        };
        let envelope = Envelope::new(
            FrameId::generate(),
            12,
            EventPosition {
                session: self.id.clone(),
                position,
                request: None,
            },
            event,
        );
        Ok(JournalEntry {
            envelope,
            operation: Some(self.receipt.key.clone()),
            cursor: Some(ObservationCursor::new(format!("observed:{n}:é"))?),
        })
    }

    fn pending(&self) -> ResultOf<Option<PendingExecution>> {
        self.db.fenced(&self.id, self.token, |tx| {
            pending::load(tx, self.db.key(&self.id), &self.receipt.execution_id)
        })
    }

    fn append(&self, entry: &JournalEntry) -> ResultOf<()> {
        self.db.append(entry, self.token, FULL)
    }

    fn tail(&self) -> ResultOf<Tail> {
        self.db.tail(&self.id, self.token, FULL)
    }
}

fn terminal() -> Phase {
    Phase::Settled {
        outcome: ExecutionOutcome::Cancelled,
    }
}

#[test]
fn reopen_checkpoint_terminal_and_retirement() -> Check {
    let root = tempfile::tempdir()?;
    let path = root.path().join("db");
    let mut case = Case::seeded(&path)?;
    let mut start = case.entry(1, Phase::Active)?;
    start.operation = None; // Optional on the pinned port.
    case.append(&start)?;
    drop(case.db);
    case.db = open(&path)?;
    let pending = case.pending()?.ok_or("lost checkpoint")?;
    assert_eq!(pending.cursor, start.cursor);
    assert_eq!(pending.key, case.receipt.key);
    assert_eq!(pending.last_lifecycle, Some(Phase::Active));
    let end = case.entry(2, terminal())?;
    case.append(&end)?;
    drop(case.db);
    case.db = open(&path)?;
    assert!(case.pending()?.is_none());
    assert!(case.append(&case.entry(3, Phase::Active)?).is_err());
    let tail = case.tail()?;
    assert_eq!(tail.high_water, 2);
    assert_eq!(tail.stream, case.stream);
    assert_eq!(tail.entries, [start, end]);
    case.db.remove(case.id.as_str(), case.token)?;
    let next = case.db.stream(case.id.as_str(), case.token)?;
    assert_ne!(next, case.stream);
    assert_eq!(case.tail()?.high_water, 0);
    assert_eq!(case.tail()?.entries.len(), 0);
    Ok(())
}

#[test]
fn rejected_appends_leave_checkpoint_and_suffix_unchanged() -> Check {
    let root = tempfile::tempdir()?;
    let case = Case::seeded(&root.path().join("db"))?;
    let start = case.entry(1, Phase::Active)?;
    case.append(&start)?;
    let before = case.pending()?;
    assert!(matches!(
        case.append(&start),
        Err(DurableStorageError::NonContiguous {
            expected: 2,
            sequence: 1
        })
    ));
    assert!(matches!(
        case.append(&case.entry(3, terminal())?),
        Err(DurableStorageError::NonContiguous {
            expected: 2,
            sequence: 3
        })
    ));
    let end = case.entry(2, terminal())?;
    let mut wrong = end.clone();
    wrong.envelope.header.metadata.position.stream = StreamId::generate();
    assert!(case.append(&wrong).is_err());
    let mut wrong = end.clone();
    wrong.cursor = start.cursor.clone();
    assert!(case.append(&wrong).is_err());
    let mut wrong = end.clone();
    wrong.operation = Some(OperationKey::new(
        case.receipt.key.principal().clone(),
        ResourceRef::Session(case.id.clone()),
        InvocationId::generate(),
    ));
    assert!(case.append(&wrong).is_err());
    assert!(case.append(&case.entry(2, Phase::Admitted)?).is_err());
    assert!(matches!(
        case.db.append(&end, 0, FULL),
        Err(DurableStorageError::StaleOwner { .. })
    ));
    assert_eq!(case.pending()?, before);
    assert_eq!(case.tail()?.entries, [start]);
    Ok(())
}

#[test]
fn abort_after_pending_delete_and_eviction_rolls_back_all_changes() -> Check {
    let root = tempfile::tempdir()?;
    let case = Case::seeded(&root.path().join("db"))?;
    let start = case.entry(1, Phase::Active)?;
    case.append(&start)?;
    let before = case.pending()?;
    let end = case.entry(2, terminal())?;
    let aborted: ResultOf<()> = case.db.fenced(&case.id, case.token, |tx| {
        append(
            tx,
            case.db.key(&case.id),
            &end,
            Retention { count: 1, ..FULL },
        )?;
        assert!(pending::load(tx, case.db.key(&case.id), &case.receipt.execution_id)?.is_none());
        assert_eq!(
            tail(tx, case.db.key(&case.id), FULL)?.entries.as_slice(),
            std::slice::from_ref(&end)
        );
        Err(invalid("abort after append"))
    });
    assert_eq!(aborted, Err(invalid("abort after append")));
    assert_eq!(case.tail()?.entries, [start]);
    assert_eq!(case.pending()?, before);
    case.append(&end)?;
    Ok(())
}

mod retention;

#[test]
fn pending_rejects_an_overflowing_snapshot_without_truncation() -> Check {
    let root = tempfile::tempdir()?;
    let case = Case::seeded(&root.path().join("db"))?;
    case.db.fenced(&case.id, case.token, |tx| {
        let key = case.db.key(&case.id);
        assert!(matches!(
            pending::list(tx, key, 0),
            Err(DurableStorageError::RecoveryLimit { max: 0 })
        ));
        assert_eq!(
            pending::list(tx, key, 1)?.as_slice(),
            std::slice::from_ref(&case.receipt)
        );
        Ok(())
    })?;
    Ok(())
}
