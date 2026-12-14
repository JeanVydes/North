//! Guard oracles at the shared SQLite boundary. No provider or wall-clock timing.
use super::*;
mod recovery;
use crate::store::{bridge_schema, journal_fixture::Journal};
use GuardedAdmission::{Continue, SealedNoStart};
use north_runtime::{ExecutionId, Fingerprint, PrincipalId, RequestKey, ScopeId, Store};
use raep_ports::DurableAdmission::{Indeterminate, Replayed, Reserved};
use raep_types::{
    CapabilitySet, Content, ContentPart, ErrorCode, ExecutionAccepted, InvocationId, Message,
    MessageId, Principal, ProtocolError, Response, StandardCapability, StandardErrorCode,
    SubjectId,
};
use std::sync::Arc;
type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;
const BINDING: [u8; 32] = [9; 32];

struct Trial {
    db: Arc<SqliteStore>,
    journal: Journal,
    owner: Owner,
    request: OperationReservation,
    token: u64,
    ctx: InvocationContext,
    job: Submission,
    _dir: tempfile::TempDir,
}

fn reservation(id: &SessionId) -> Check<OperationReservation> {
    let session = raep_types::SessionId::new(id.as_str())?;
    let key = OperationKey::new(
        Principal {
            subject: SubjectId::new("alice")?,
            tenant: None,
        },
        ResourceRef::Session(session.clone()),
        InvocationId::generate(),
    );
    Ok(OperationReservation {
        session,
        key,
        fingerprint: raep_core::Fingerprint::new([8; 32]),
        intent: OperationIntent::Submission {
            input: Box::new(Message {
                id: MessageId::generate(),
                content: Content::new(vec![ContentPart::Text("hello".into())])?,
            }),
            negotiated: CapabilitySet::new(),
        },
        now_millis: 1000,
        retention_millis: 100,
        allow_effect: true,
        retry_with_stable_key: false,
    })
}

fn trial() -> Check<Trial> {
    let dir = tempfile::tempdir()?;
    let db = Arc::new(bridge_schema::open(&dir.path().join("db"), DDL)?);
    let owner = Owner::new(PrincipalId::new("alice")?, ScopeId::new("work")?);
    let id = db.create(
        &owner,
        &RequestKey::new("create")?,
        &Fingerprint::new("create-fp")?,
        &SessionId::new("id")?,
    )?;
    let journal = Journal::shared(db.clone(), owner.clone(), BINDING);
    let token = journal.acquire(id.as_str(), "first", 10)?.fencing_token;
    let request = reservation(&id)?;
    assert_eq!(journal.reserve_operation(&request, token)?, Reserved);
    let ctx = InvocationContext::new(
        request.key.clone(),
        request.fingerprint.clone(),
        CapabilitySet::new(),
    );
    let (key, fp) = crate::wire::identity(&ctx, &BINDING)?;
    let job = Submission::new(Some(id), key, fp, ExecutionId::new("first")?);
    Ok(Trial {
        db,
        journal,
        owner,
        request,
        token,
        ctx,
        job,
        _dir: dir,
    })
}

impl Trial {
    fn start(&self) -> ResultOf<GuardedAdmission> {
        admit(&self.db, &self.owner, &self.job, &self.ctx, &BINDING)
    }

    fn inspect(&self) -> ResultOf<GuardedAdmission> {
        reconcile(&self.db, &self.owner, &self.job, &self.ctx, &BINDING)
    }

    fn settle(&self, out: &Response) -> Result<(), DurableStorageError> {
        let r = &self.request;
        self.journal
            .settle_operation(&r.session, &r.key, &r.fingerprint, out, 1000, self.token)
    }

    fn check(&self, phase: &str, executions: i64) -> Check {
        let db = self.db.connection.lock().map_err(|_| "poisoned")?;
        let actual: (String, i64) = db.query_row(
            "SELECT phase,(SELECT count(*) FROM executions) FROM bridge_markers",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(actual, (phase.to_owned(), executions));
        Ok(())
    }

    fn inject(&self, statement: &str) -> Check {
        self.db
            .connection
            .lock()
            .map_err(|_| "poisoned")?
            .execute_batch(statement)?;
        Ok(())
    }

    fn recover(&mut self) -> Check {
        let r = &mut self.request;
        let snapshot = self
            .journal
            .recover_fixture(r.session.as_str(), 4, 8192, 4, self.token)?;
        assert_eq!(snapshot.pending_submissions.len(), 1);
        assert_eq!(
            self.journal.reserve_operation(r, self.token)?,
            Indeterminate
        );
        assert!(self.start().is_err());
        self.request.retry_with_stable_key = true;
        assert_eq!(
            self.journal.reserve_operation(&self.request, self.token)?,
            Reserved
        );
        Ok(())
    }
}

fn accepted(id: &str) -> Check<Response> {
    Ok(Response::Accepted(ExecutionAccepted {
        execution: raep_types::ExecutionId::new(id)?,
    }))
}

fn conflict() -> Response {
    Response::Rejected(ProtocolError::new(
        ErrorCode::Standard(StandardErrorCode::Conflict),
        "excluded",
    ))
}

#[test]
fn only_one_dispatch_and_one_exact_receipt_even_after_recovery() -> Check {
    let mut f = trial()?;
    let out = accepted("first")?;
    assert!(f.inspect().is_err());
    assert!(f.settle(&out).is_err());
    assert!(f.settle(&conflict()).is_err());
    f.check("fresh", 0)?;
    assert!(matches!(f.start()?, Continue(Admission::Fresh(id)) if &id==f.job.execution()));
    f.recover()?;
    let replay = Submission::new(
        f.job.session().cloned(),
        f.job.key().clone(),
        f.job.fingerprint().clone(),
        ExecutionId::new("different")?,
    );
    assert!(
        matches!(admit(&f.db,&f.owner,&replay,&f.ctx,&BINDING)?,Continue(Admission::Replay(id)) if &id==f.job.execution())
    );
    assert!(matches!(f.inspect()?,Continue(Admission::Replay(id)) if &id==f.job.execution()));
    assert!(f.settle(&accepted("different")?).is_err());
    assert!(f.settle(&conflict()).is_err());
    f.settle(&out)?;
    assert!(f.start().is_err());
    // Model removal of the pending index independently of the event codec.
    f.inject("DELETE FROM pending_executions")?;
    f.request.now_millis = 1101;
    assert_eq!(
        f.journal.reserve_operation(&f.request, f.token)?,
        Replayed {
            outcome: Box::new(out)
        }
    );
    f.check("consumed", 1)
}

#[test]
fn deadline_and_replacement_both_invalidate_the_original_callback() -> Check {
    let mut f = trial()?;
    f.inject("UPDATE clock SET millis=10")?;
    assert!(f.start().is_err());
    let replacement = f
        .journal
        .acquire(f.request.session.as_str(), "second", 10)?;
    assert!(replacement.fencing_token > f.token);
    assert!(f.start().is_err());
    f.check("fresh", 0)?;
    f.token = replacement.fencing_token;
    f.recover()?;
    assert!(matches!(f.start()?, SealedNoStart));
    f.check("sealed", 0)
}

#[test]
fn same_token_recovery_and_receipt_expiry_never_reopen_dispatch() -> Check {
    let mut f = trial()?;
    f.recover()?;
    assert!(matches!(f.inspect()?, SealedNoStart));
    assert!(matches!(f.start()?, SealedNoStart));
    assert!(f.settle(&accepted("first")?).is_err());
    f.settle(&conflict())?;
    f.request.now_millis = 1101;
    assert_eq!(f.journal.reserve_operation(&f.request, f.token)?, Reserved);
    assert!(matches!(f.start()?, SealedNoStart));
    f.settle(&conflict())?;
    f.check("sealed", 0)?;
    f.inject("DELETE FROM bridge_markers")?;
    f.request.now_millis = 1202;
    assert!(matches!(
        f.journal.reserve_operation(&f.request, f.token),
        Err(DurableStorageError::Integrity(_))
    ));
    let db = f.db.connection.lock().map_err(|_| "poisoned")?;
    let retained: bool = db.query_row(
        "SELECT state='terminal' AND recorded_at=1000 AND NOT EXISTS(SELECT 1 FROM executions)
         FROM operations",
        [],
        |row| row.get(0),
    )?;
    assert!(retained);
    Ok(())
}

#[test]
fn changing_a_commitment_even_with_a_matching_new_host_fingerprint_is_not_authority() -> Check {
    let f = trial()?;
    let key = f.request.key.clone();
    let changed = InvocationContext::new(
        key.clone(),
        raep_core::Fingerprint::new([7; 32]),
        CapabilitySet::new(),
    );
    let caps = InvocationContext::new(
        key,
        f.request.fingerprint.clone(),
        [StandardCapability::ClientTools].into_iter().collect(),
    );
    for (ctx, binding) in [(&changed, BINDING), (&caps, BINDING), (&f.ctx, [1; 32])] {
        let (key, fp) = crate::wire::identity(ctx, &binding)?;
        let forged = Submission::new(
            f.job.session().cloned(),
            key,
            fp,
            ExecutionId::new("other")?,
        );
        assert!(admit(&f.db, &f.owner, &forged, ctx, &binding).is_err());
    }
    f.check("fresh", 0)?;
    assert!(matches!(f.start()?, Continue(Admission::Fresh(_))));
    Ok(())
}

#[test]
fn failure_after_execution_insert_rolls_back_both_sides() -> Check {
    let f = trial()?;
    f.inject(
        "CREATE TEMP TRIGGER refuse BEFORE UPDATE ON bridge_markers
        WHEN NEW.phase='consumed' BEGIN SELECT RAISE(ABORT,'forced'); END;",
    )?;
    assert!(matches!(f.start(), Err(StoreError::Backend(_))));
    f.check("fresh", 0)?;
    f.inject("DROP TRIGGER refuse")?;
    assert!(matches!(f.start()?, Continue(Admission::Fresh(_))));
    f.check("consumed", 1)
}

#[test]
fn damaged_or_unpaired_reservation_cannot_start() -> Check {
    for statement in [
        "UPDATE prepared_submissions SET input=X'00'",
        "UPDATE operations SET state='indeterminate'",
        "UPDATE operations SET fingerprint=zeroblob(32)",
        "UPDATE bridge_markers SET binding=zeroblob(32)",
        "UPDATE bridge_markers SET generation=1",
        "DELETE FROM prepared_submissions",
    ] {
        let f = trial()?;
        f.inject(statement)?;
        assert!(matches!(f.start(), Err(StoreError::Corrupt)), "{statement}");
        f.check("fresh", 0)?;
    }
    Ok(())
}
