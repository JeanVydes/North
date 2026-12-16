//! Embedded consumer using only typed capabilities chosen by its host.
use super::*;
use north_runtime::{Admission, supervisor::admit_behavior};
use std::sync::atomic::AtomicBool;
use tokio::sync::oneshot;

// The consumer owns the operation signatures and errors. Authority is not an
// operation on this interface. Neither method performs an external effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    Denied,
    Overflow,
}

trait Arithmetic {
    fn double(&self, value: u16) -> Result<u16, Fault>;
    fn increment(&self, value: u16) -> Result<u16, Fault>;
}

struct ArithmeticFor<F>(F);

impl<F: Fn() -> Result<(), Fault>> Arithmetic for ArithmeticFor<F> {
    fn double(&self, value: u16) -> Result<u16, Fault> {
        self.0()?;
        value.checked_mul(2).ok_or(Fault::Overflow)
    }
    fn increment(&self, value: u16) -> Result<u16, Fault> {
        self.0()?;
        value.checked_add(1).ok_or(Fault::Overflow)
    }
}

async fn consume(
    arithmetic: impl Arithmetic,
    ready: oneshot::Sender<()>,
    resume: oneshot::Receiver<()>,
) -> Result<u16, Fault> {
    let partial = arithmetic.increment(arithmetic.double(20)?)?;
    ready.send(()).map_err(|()| Fault::Denied)?;
    resume.await.map_err(|_| Fault::Denied)?;
    match arithmetic.increment(partial) {
        Err(Fault::Denied) => Ok(partial), // The consumer decides whether it can finish.
        other => other,
    }
}

// Fixed inputs and binding in this host. The effective kind is part of the
// commitment, even if the client uses exactly the same key in both domains.
const BEHAVIOR: &str = "behavior:arithmetic:v1:20:local";
const INFERENCE: &str = "inference:fixture:native:v1:messages:local";

fn intent(key: &str, fingerprint: &str, id: &str) -> Check<Submission> {
    Ok(Submission::new(
        None,
        RequestKey::new(key)?,
        Fingerprint::new(fingerprint)?,
        ExecutionId::new(id)?,
    ))
}

async fn assert_lifecycle(
    reader: &ObservationReader<Memory>,
    owner: &Owner,
    id: &ExecutionId,
    outcome: Outcome,
) -> Check {
    let mut cursor = Cursor::new(0);
    for expected in [Observation::Started, Observation::Terminal(outcome)] {
        let (next, event) = reader
            .next(owner, id, cursor)
            .await?
            .ok_or("missing event")?;
        assert_eq!(event, expected);
        cursor = next;
    }
    assert_eq!(reader.next(owner, id, cursor).await?, None);
    Ok(())
}

#[tokio::test]
async fn admitted_behavior_keeps_its_result_when_a_capability_is_revoked() -> Check {
    tokio::time::timeout(Duration::from_secs(5), revoke_during_run()).await?
}

async fn revoke_during_run() -> Check {
    let (owner, provider, calls) = fixture()?;
    let generation = ModelRequest::new(provider.model.clone(), messages());
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let binding = BoundModel::new(Arc::new(provider), [1; 32]);
    let (runtime, worker) =
        Supervisor::start(Memory::new(), &owner, one, one, stop.clone()).await?;
    let request = intent("same", BEHAVIOR, "work")?;
    let id = request.execution().clone();
    let allowed = Arc::new(AtomicBool::new(true));
    let edge = allowed.clone();
    let (ready, started) = oneshot::channel();
    let (release, resume) = oneshot::channel();
    let expected = id.clone();
    let (receipt, output) = admit_behavior(&runtime, &owner, request, move |assigned, _, _| {
        if assigned != expected {
            return Err(Fault::Denied);
        }
        let capability = ArithmeticFor(move || {
            edge.load(Ordering::Acquire)
                .then_some(())
                .ok_or(Fault::Denied)
        });
        Ok(consume(capability, ready, resume))
    })
    .await?;
    assert_eq!(receipt, Admission::Fresh(id.clone()));
    started.await?;
    check_replays(&runtime, &owner, &id, generation, &binding).await?;
    allowed.store(false, Ordering::Release);
    release.send(()).map_err(|()| "premature termination")?;
    assert_eq!(output.ok_or("missing result port")?.await?, Ok(41));
    assert_lifecycle(&runtime.observations(), &owner, &id, Outcome::Completed).await?;
    stop.cancel();
    worker.await??;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    Ok(())
}

async fn check_replays(
    runtime: &Supervisor<Memory>,
    owner: &Owner,
    id: &ExecutionId,
    generation: ModelRequest,
    binding: &BoundModel,
) -> Check {
    let entries = Arc::new(AtomicUsize::new(0));
    let bind = {
        let entries = entries.clone();
        move |_, _, _: north_runtime::supervisor::ParentScope<'_, Memory>| {
            entries.fetch_add(1, Ordering::SeqCst);
            Ok::<_, Fault>(std::future::ready(42_u16))
        }
    };
    let (receipt, output) = admit_behavior(
        runtime,
        owner,
        intent("same", BEHAVIOR, "unused")?,
        bind.clone(),
    )
    .await?;
    assert_eq!(receipt, Admission::Replay(id.clone()));
    assert!(output.is_none());
    assert!(matches!(
        runtime
            .submit(
                owner,
                intent("same", INFERENCE, "wrong")?,
                binding.clone(),
                generation.clone()
            )
            .await,
        Err(SupervisionError::Conflict)
    ));
    // The active behavior does not consume the only inference permit.
    let inference = runtime
        .submit(
            owner,
            intent("different", INFERENCE, "native")?,
            binding.clone(),
            generation,
        )
        .await?;
    assert_eq!(
        assert_trace(&runtime.observations(), owner, &inference).await?,
        FinishReason::Length
    );
    assert!(matches!(
        admit_behavior(
            runtime,
            owner,
            intent("different", BEHAVIOR, "wrong")?,
            bind
        )
        .await,
        Err(SupervisionError::Conflict)
    ));
    assert_eq!(entries.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn binding_rejection_settles_once_and_replay_never_rebinds() -> Check {
    tokio::time::timeout(Duration::from_secs(5), rejection()).await?
}

async fn rejection() -> Check {
    let owner = Owner::new(PrincipalId::new("consumer")?, ScopeId::new("local")?);
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let (runtime, worker) =
        Supervisor::start(Memory::new(), &owner, one, one, stop.clone()).await?;
    let attempts = Arc::new(AtomicUsize::new(0));
    let bindings = attempts.clone();
    let request = intent("deny", BEHAVIOR, "rejected")?;
    let id = request.execution().clone();
    let bind = move |_, _, _: north_runtime::supervisor::ParentScope<'_, Memory>| {
        bindings.fetch_add(1, Ordering::SeqCst);
        Err::<std::future::Ready<u16>, _>(Fault::Denied)
    };
    let (receipt, output) = admit_behavior(&runtime, &owner, request.clone(), bind.clone()).await?;
    assert_eq!(receipt, Admission::Fresh(id.clone()));
    assert!(output.ok_or("no result receiver")?.await.is_err());
    assert_lifecycle(&runtime.observations(), &owner, &id, Outcome::Failed).await?;
    let (again, output) = admit_behavior(&runtime, &owner, request, bind).await?;
    assert_eq!(again, Admission::Replay(id));
    assert!(output.is_none());
    stop.cancel();
    worker.await??;
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn busy_shared_inbox_preserves_receipts_across_work_kinds() -> Check {
    let (owner, provider, calls) = fixture()?;
    let generation = ModelRequest::new(provider.model.clone(), messages());
    let stop = CancellationToken::new();
    let one = NonZeroUsize::MIN;
    let binding = BoundModel::new(Arc::new(provider), [1; 32]);
    let (runtime, worker) =
        Supervisor::start(Memory::new(), &owner, one, one, stop.clone()).await?;
    let original = intent("native", INFERENCE, "initial")?;
    let id = runtime
        .submit(
            &owner,
            original.clone(),
            binding.clone(),
            generation.clone(),
        )
        .await?;
    let reader = runtime.observations();
    assert_eq!(
        assert_trace(&reader, &owner, &id).await?,
        FinishReason::Length
    );
    // On this current-thread executor the first future occupies the sole
    // inbox position before the second polls. No timer or scheduler race.
    let next = intent("new", BEHAVIOR, "fresh")?;
    let (new, replay) = tokio::join!(biased;
        admit_behavior(&runtime,&owner,next,|_,_,_|Ok::<_, Fault>(std::future::ready(7u16))),
        runtime.submit(&owner,original,binding.clone(), generation)
    );
    assert_eq!(replay?, id);
    assert_eq!(new?.1.ok_or("missing channel")?.await?, 7);
    stop.cancel();
    worker.await??;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    Ok(())
}

#[path = "behavior/delivery.rs"]
mod delivery;
