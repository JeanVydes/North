//! Authority, expiry and settlement concurrency for retained results.
use crate::Memory;
use crate::result::tests::{Inspect, submission};
use north_runtime::{
    Admission, Cursor, ExecutionId, Observation, Owner, PrincipalId, ResultContract,
    ResultLifetime, RetainedStatus, RetentionPolicy, ScopeId,
    supervisor::{SupervisionError, Supervisor, admit_behavior},
};
use std::{
    convert::Infallible,
    error::Error,
    num::{NonZeroU32, NonZeroU64, NonZeroUsize},
    sync::Arc,
    time::Duration,
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

type Test = Result<(), Box<dyn Error>>;
type ReadOutcome = Result<RetainedStatus, SupervisionError<Infallible>>;
type Worker = tokio::task::JoinHandle<Result<(), SupervisionError<Infallible>>>;

fn make_owner(principal: &str, scope: &str) -> Result<Owner, north_runtime::InvalidInput> {
    Ok(Owner::new(
        PrincipalId::new(principal)?,
        ScopeId::new(scope)?,
    ))
}

async fn start(
    memory: Arc<Memory>,
    owner: &Owner,
) -> Result<(Supervisor<Inspect>, Worker, CancellationToken), Box<dyn Error>> {
    let cap = NonZeroUsize::MIN;
    let stop = CancellationToken::new();
    let (s, worker) =
        Supervisor::start(Inspect(memory, None), owner, cap, cap, stop.clone()).await?;
    Ok((s, worker, stop))
}

async fn shutdown(stop: CancellationToken, worker: Worker) -> Test {
    stop.cancel();
    worker.await??;
    Ok(())
}

async fn read_retained(
    s: &Supervisor<Inspect>,
    owner: &Owner,
    id: &ExecutionId,
    contract: &ResultContract,
) -> ReadOutcome {
    let reader = s.retained_result_reader(
        owner,
        None,
        id.clone(),
        contract.clone(),
        CancellationToken::new(),
    )?;
    reader.read().await
}

async fn wait_completed(s: &Supervisor<Inspect>, owner: &Owner, id: &ExecutionId) -> Test {
    let mut cursor = Cursor::new(0);
    loop {
        let (at, event) = s
            .observations()
            .next(owner, id, cursor)
            .await?
            .ok_or("missing terminal")?;
        if let Observation::Terminal(outcome) = event {
            if outcome == north_runtime::Outcome::Completed {
                return Ok(());
            }
            return Err(format!("unexpected outcome: {outcome:?}").into());
        }
        cursor = at;
    }
}

fn encode_number(n: u8, bytes: &mut [u8]) -> Result<usize, ()> {
    *bytes.first_mut().ok_or(())? = n;
    Ok(1)
}

async fn admit_answer(
    s: &Supervisor<Inspect>,
    owner: &Owner,
    name: &str,
    contract: &ResultContract,
    ttl: ResultLifetime,
) -> Result<ExecutionId, Box<dyn Error>> {
    let cap = NonZeroUsize::MIN;
    let policy = RetentionPolicy::new(contract.clone(), ttl, cap);
    let request = submission(name)?.retaining(policy, encode_number)?;
    let (admitted, None) = admit_behavior(s, owner, request, |_, _, _| {
        Ok::<_, ()>(std::future::ready(42))
    })
    .await?
    else {
        return Err("expected fresh".into());
    };
    let Admission::Fresh(id) = admitted else {
        return Err("expected fresh".into());
    };
    wait_completed(s, owner, &id).await?;
    Ok(id)
}

#[tokio::test]
async fn foreign_principal_scope_or_contract_cannot_read_retained_result() -> Test {
    let cap = NonZeroUsize::MIN;
    let memory = Arc::new(Memory::with_result_limits(cap, cap)?);
    let owner = make_owner("p", "scope")?;
    let other_scope = make_owner("p", "scope-b")?;
    let other_principal = make_owner("q", "scope")?;
    let contract = ResultContract::new("number", NonZeroU32::MIN)?;
    let (s, worker, stop) = start(memory.clone(), &owner).await?;
    let id = admit_answer(
        &s,
        &owner,
        "scope-check",
        &contract,
        ResultLifetime::Elapsed(NonZeroU64::MAX),
    )
    .await?;
    assert_eq!(
        read_retained(&s, &owner, &id, &contract).await?,
        RetainedStatus::Ready(vec![42])
    );
    assert!(matches!(
        s.retained_result_reader(
            &other_scope,
            None,
            id.clone(),
            contract.clone(),
            CancellationToken::new()
        ),
        Err(SupervisionError::Missing)
    ));
    let wrong_contract = ResultContract::new("other", NonZeroU32::MIN)?;
    assert!(matches!(
        read_retained(&s, &owner, &id, &wrong_contract).await,
        Err(SupervisionError::Missing)
    ));
    let (scope_supervisor, scope_worker, scope_stop) = start(memory.clone(), &other_scope).await?;
    assert!(matches!(
        read_retained(&scope_supervisor, &other_scope, &id, &contract).await,
        Err(SupervisionError::Missing)
    ));
    let (principal_supervisor, principal_worker, principal_stop) =
        start(memory, &other_principal).await?;
    assert!(matches!(
        read_retained(&principal_supervisor, &other_principal, &id, &contract).await,
        Err(SupervisionError::Missing)
    ));
    shutdown(scope_stop, scope_worker).await?;
    shutdown(principal_stop, principal_worker).await?;
    shutdown(stop, worker).await?;
    Ok(())
}

#[tokio::test]
async fn expiry_races_with_concurrent_reads_without_serving_stale_bytes() -> Test {
    let cap = NonZeroUsize::MIN;
    let memory = Arc::new(Memory::with_result_limits(cap, cap)?);
    let owner = make_owner("p", "scope")?;
    let contract = ResultContract::new("number", NonZeroU32::MIN)?;
    let ttl = NonZeroU64::new(500).ok_or("ttl")?;
    let (s, worker, stop) = start(memory, &owner).await?;
    let id = admit_answer(
        &s,
        &owner,
        "expiring",
        &contract,
        ResultLifetime::Elapsed(ttl),
    )
    .await?;
    assert_eq!(
        read_retained(&s, &owner, &id, &contract).await?,
        RetainedStatus::Ready(vec![42])
    );
    let mut readers = Vec::new();
    for _ in 0..4 {
        let sup = s.clone();
        let own = owner.clone();
        let exec = id.clone();
        let contract = contract.clone();
        readers.push(tokio::spawn(async move {
            let mut expired = 0usize;
            for _ in 0..20 {
                match read_retained(&sup, &own, &exec, &contract)
                    .await
                    .map_err(|error| error.to_string())?
                {
                    RetainedStatus::Ready(bytes) if bytes == vec![42] => {}
                    RetainedStatus::Expired => expired = expired.saturating_add(1),
                    other => return Err(format!("unexpected status: {other:?}")),
                }
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
            Ok::<usize, String>(expired)
        }));
    }
    let mut expired = 0usize;
    for reader in readers {
        let count = reader.await.map_err(|_| "reader task failed")??;
        expired = expired.saturating_add(count);
    }
    assert!(expired > 0, "concurrent readers never observed expiry");
    assert_eq!(
        read_retained(&s, &owner, &id, &contract).await?,
        RetainedStatus::Expired
    );
    shutdown(stop, worker).await?;
    Ok(())
}

#[tokio::test]
async fn settlement_publishes_terminal_and_result_atomically() -> Test {
    let cap = NonZeroUsize::MIN;
    let memory = Arc::new(Memory::with_result_limits(cap, cap)?);
    let owner = make_owner("p", "scope")?;
    let contract = ResultContract::new("number", NonZeroU32::MIN)?;
    let policy = RetentionPolicy::new(
        contract.clone(),
        ResultLifetime::Elapsed(NonZeroU64::MAX),
        cap,
    );
    let (s, worker, stop) = start(memory, &owner).await?;
    let (go, wait) = oneshot::channel::<()>();
    let request = submission("atomic")?.retaining(policy, encode_number)?;
    let (Admission::Fresh(id), None) = admit_behavior(&s, &owner, request, move |_, _, _| {
        Ok::<_, ()>(async move {
            let _ = wait.await;
            42u8
        })
    })
    .await?
    else {
        return Err("expected fresh".into());
    };
    let sup = s.clone();
    let own = owner.clone();
    let exec = id.clone();
    let reader_contract = contract.clone();
    let (pending_signal, pending_seen) = oneshot::channel::<()>();
    let reader_task = tokio::spawn(async move {
        let reader = sup
            .retained_result_reader(&own, None, exec, reader_contract, CancellationToken::new())
            .map_err(|error| error.to_string())?;
        assert_eq!(
            reader.read().await.map_err(|error| error.to_string())?,
            RetainedStatus::Pending
        );
        let _ = pending_signal.send(());
        for _ in 0..1000 {
            match reader.read().await.map_err(|error| error.to_string())? {
                RetainedStatus::Pending => {}
                RetainedStatus::Ready(bytes) => {
                    assert_eq!(bytes, vec![42]);
                    return Ok::<(), String>(());
                }
                other => return Err(format!("unexpected status: {other:?}")),
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        Err("result never became ready".to_owned())
    });
    pending_seen
        .await
        .map_err(|_| "pending read never observed")?;
    go.send(()).map_err(|()| "behavior lost")?;
    reader_task.await.map_err(|_| "reader task failed")??;
    wait_completed(&s, &owner, &id).await?;
    assert_eq!(
        read_retained(&s, &owner, &id, &contract).await?,
        RetainedStatus::Ready(vec![42])
    );
    shutdown(stop, worker).await?;
    Ok(())
}
