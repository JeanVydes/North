//! Inspect physical release without exposing table internals or changing production APIs.
use crate::{MAX_EXECUTIONS, Memory, ResultOf, lock, result::Slot};
use north_runtime::{
    Admission, Change, Cursor, ExecutionId, Fingerprint, Observation, Owner, PrincipalId,
    RequestKey, ResultContract, ResultLifetime, ResultReadScope, RetainedStatus, RetentionPolicy,
    Revision, ScopeId, SessionId, Snapshot, Store, Submission,
    supervisor::{SupervisionError, Supervisor, admit_behavior},
};
use std::{
    convert::Infallible,
    error::Error,
    num::{NonZeroU32, NonZeroU64, NonZeroUsize},
    sync::Arc,
    time::Duration,
};
use tokio_util::sync::CancellationToken;

/// Transparent ownership for this white-box test: no simulated returns, time or writes.
pub(crate) struct Inspect(pub(crate) Arc<Memory>, pub(crate) Option<CancellationToken>);
macro_rules! forward {
    ($($method:ident ($($arg:ident : $ty:ty),* $(,)?) -> $out:ty);* $(;)?) => {
        $(async fn $method(&self, $($arg: $ty),*) -> ResultOf<$out> {
            self.0.$method($($arg),*).await
        })*
    }
}

impl Store for Inspect {
    type Error = Infallible;
    fn check_result_support(&self) -> ResultOf<()> {
        self.0.check_result_support()
    }
    async fn read_retained(&self, grant: &ResultReadScope) -> ResultOf<RetainedStatus> {
        let result = self.0.read_retained(grant).await;
        if matches!(&result, Ok(RetainedStatus::Ready(bytes)) if bytes == &[42])
            && let Some(token) = &self.1
        {
            token.cancel();
        }
        result
    }
    forward! {

        create(o: &Owner, k: &RequestKey, f: &Fingerprint, s: &SessionId) -> SessionId;
        exists(o: &Owner, s: &SessionId) -> bool;
        close(o: &Owner, s: &SessionId) -> ();
        belongs_to_session(o: &Owner, e: &ExecutionId, s: &SessionId) -> bool;
        receipt(o: &Owner, s: &Submission) -> Option<ExecutionId>;
        admit(o: &Owner, s: &Submission) -> Admission;
        snapshot(o: &Owner, e: &ExecutionId) -> Snapshot;
        change(o: &Owner, e: &ExecutionId, r: Revision, a: Change<'_>) -> Snapshot;
        request_cancel(o: &Owner, e: &ExecutionId) -> Snapshot;
        next(o: &Owner, e: &ExecutionId, c: Cursor) -> Option<(Cursor, Observation)>;
        pending(o: &Owner, n: NonZeroUsize) -> Vec<(ExecutionId, Snapshot)>;
    }
}

pub(crate) fn submission(name: &str) -> Result<Submission, north_runtime::InvalidInput> {
    Ok(Submission::new(
        None,
        RequestKey::new(name)?,
        Fingerprint::new("action")?,
        ExecutionId::new(name)?,
    ))
}

#[tokio::test]
async fn full_receipt_table_releases_expired_body_without_reading_or_removing_its_identity()
-> Result<(), Box<dyn Error>> {
    let cap = NonZeroUsize::MIN;
    let memory = Arc::new(Memory::with_result_limits(cap, cap)?);
    let owner = Owner::new(PrincipalId::new("p")?, ScopeId::new("scope")?);
    let stop = CancellationToken::new();
    let (s, worker) = Supervisor::start(
        Inspect(memory.clone(), None),
        &owner,
        cap,
        cap,
        stop.clone(),
    )
    .await?;
    let policy = RetentionPolicy::new(
        ResultContract::new("number", NonZeroU32::MIN)?,
        ResultLifetime::Elapsed(NonZeroU64::MIN),
        cap,
    );
    let request = |name| -> Result<_, north_runtime::InvalidInput> {
        submission(name)?.retaining(policy.clone(), |n: u8, bytes| {
            *bytes.first_mut().ok_or(())? = n;
            Ok::<_, ()>(1)
        })
    };
    let (Admission::Fresh(id), None) = admit_behavior(&s, &owner, request("body")?, |_, _, _| {
        Ok::<_, ()>(std::future::ready(42))
    })
    .await?
    else {
        return Err("expected retained receipt".into());
    };
    let mut cursor = Cursor::new(0);
    loop {
        let (at, event) = s
            .observations()
            .next(&owner, &id, cursor)
            .await?
            .ok_or("no terminal")?;
        if let Observation::Terminal(outcome) = event {
            assert_eq!(outcome, north_runtime::Outcome::Completed);
            break;
        }
        cursor = at;
    }
    for index in 1..MAX_EXECUTIONS {
        let unused = submission(&format!("ordinary-{index}"))?;
        // Existing receipts count independently of result eligibility.
        assert!(matches!(
            memory.admit(&owner, &unused).await?,
            Admission::Fresh(_)
        ));
    }
    tokio::time::sleep(Duration::from_millis(5)).await;
    let inspect = |expired| -> Result<(), Box<dyn Error>> {
        let tables = lock(&memory.state)?;
        assert_eq!(tables.executions.len(), MAX_EXECUTIONS);
        let record = tables
            .executions
            .iter()
            .find(|r| r.id == id)
            .ok_or("execution removed")?;
        if expired {
            assert!(matches!(record.output, Slot::Expired));
        } else {
            assert!(matches!(record.output, Slot::Ready { .. }));
        }
        Ok(())
    };
    inspect(false)?;
    tokio::time::sleep(Duration::from_millis(5)).await;
    let attempt = admit_behavior(&s, &owner, request("over-full")?, |_, _, _| {
        Ok::<_, ()>(std::future::ready(14))
    })
    .await;
    assert!(
        attempt.is_ok(),
        "expired terminal record should not permanently exhaust capacity"
    );
    let original = submission("body")?.with_retention(policy)?;
    assert_eq!(
        memory.receipt(&owner, &original).await?,
        Some(id),
        "idempotency identity must remain"
    );
    stop.cancel();
    worker.await??;
    Ok(())
}

#[tokio::test]
async fn revoked_during_backend_read_is_denied_at_handoff() -> Result<(), Box<dyn Error>> {
    let cap = NonZeroUsize::MIN;
    let memory = Arc::new(Memory::with_result_limits(cap, cap)?);
    let owner = Owner::new(PrincipalId::new("p")?, ScopeId::new("scope")?);
    let grant = CancellationToken::new();
    let stop = CancellationToken::new();
    let (s, worker) = Supervisor::start(
        Inspect(memory, Some(grant.clone())),
        &owner,
        cap,
        cap,
        stop.clone(),
    )
    .await?;
    let contract = ResultContract::new("number", NonZeroU32::MIN)?;
    let policy = RetentionPolicy::new(
        contract.clone(),
        ResultLifetime::Elapsed(NonZeroU64::MAX),
        cap,
    );
    let request = submission("read-race")?.retaining(policy, |n: u8, bytes| {
        *bytes.first_mut().ok_or(())? = n;
        Ok::<_, ()>(1)
    })?;
    let (Admission::Fresh(id), None) = admit_behavior(&s, &owner, request, |_, _, _| {
        Ok::<_, ()>(std::future::ready(42))
    })
    .await?
    else {
        return Err("expected fresh".into());
    };
    let mut cursor = Cursor::new(0);
    loop {
        let (at, event) = s
            .observations()
            .next(&owner, &id, cursor)
            .await?
            .ok_or("missing terminal")?;
        if let Observation::Terminal(outcome) = event {
            assert_eq!(outcome, north_runtime::Outcome::Completed);
            break;
        }
        cursor = at;
    }
    let reader = s.retained_result_reader(&owner, None, id, contract, grant.clone())?;
    assert!(matches!(
        reader.read().await,
        Err(SupervisionError::Missing)
    ));
    assert!(grant.is_cancelled());
    stop.cancel();
    worker.await??;
    Ok(())
}
