//! Real embedded supervisor and production Memory profile; no remote delivery implied.
#[path = "retained/resources.rs"]
mod resources;

use north_runtime::{
    Admission, Cursor, ExecutionId, Fingerprint, Observation, Outcome, Owner, PrincipalId,
    RequestKey, ResultContract, ResultLifetime, RetainedStatus, RetentionPolicy, ScopeId,
    SessionId, Submission,
    supervisor::{BehaviorRequest, SupervisionError, Supervisor, admit_behavior},
};
use north_store_memory::Memory;
use std::{
    error::Error,
    num::{NonZeroU32, NonZeroU64, NonZeroUsize},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

type Test = Result<(), Box<dyn Error>>;
type ResultOf<T> = Result<T, Box<dyn Error>>;

fn policy(budget: usize, session: bool) -> ResultOf<RetentionPolicy> {
    let ms = NonZeroU64::new(60_000).ok_or("duration")?;
    Ok(RetentionPolicy::new(
        ResultContract::new("test.utf8", NonZeroU32::MIN)?,
        if session {
            ResultLifetime::ElapsedOrSessionClose(ms)
        } else {
            ResultLifetime::Elapsed(ms)
        },
        NonZeroUsize::new(budget).ok_or("capacity")?,
    ))
}

fn request(key: &str, proposed: &str, session: Option<SessionId>) -> ResultOf<Submission> {
    Ok(Submission::new(
        session,
        RequestKey::new(key)?,
        Fingerprint::new("exact")?,
        ExecutionId::new(proposed)?,
    ))
}

fn utf8(value: Vec<u8>, mut slice: &mut [u8]) -> std::io::Result<usize> {
    let size = value.len();
    std::io::copy(&mut std::io::Cursor::new(value), &mut slice)?;
    Ok(size)
}

fn retained(
    key: &str,
    proposed: &str,
    session: Option<SessionId>,
    bytes: usize,
) -> ResultOf<BehaviorRequest<Vec<u8>>> {
    let scope = session.is_some();
    Ok(request(key, proposed, session)?.retaining(policy(bytes, scope)?, utf8)?)
}

async fn terminal(s: &Supervisor<Memory>, owner: &Owner, id: &ExecutionId) -> ResultOf<Outcome> {
    let reader = s.observations();
    let mut cursor = Cursor::new(0);
    loop {
        let (at, event) = reader.next(owner, id, cursor).await?.ok_or("no terminal")?;
        if let Observation::Terminal(outcome) = event {
            return Ok(outcome);
        }
        cursor = at;
    }
}

async fn with_runtime(
    memory: Memory,
    parallelism: usize,
    work: impl AsyncFnOnce(&Supervisor<Memory>, &Owner) -> Test,
) -> Test {
    let owner = Owner::new(PrincipalId::new("operator")?, ScopeId::new("local")?);
    let stop = CancellationToken::new();
    let count = NonZeroUsize::new(parallelism).ok_or("parallelism")?;
    let (s, worker) = Supervisor::start(memory, &owner, count, count, stop.clone()).await?;
    let result = tokio::time::timeout(Duration::from_secs(4), work(&s, &owner)).await;
    stop.cancel();
    tokio::time::timeout(Duration::from_secs(4), worker).await???;
    result?
}

#[tokio::test]
async fn retained_read_uses_exact_live_grant_and_never_repeats_lost_delivery() -> Test {
    let cap = NonZeroUsize::new(17_001).ok_or("cap")?;
    with_runtime(
        Memory::with_result_limits(cap, cap)?,
        1,
        async |s, owner| {
            let counter = Arc::new(AtomicUsize::new(0));
            let effect = counter.clone();
            let (go, wait) = oneshot::channel();
            let initial = retained("key", "run", None, cap.get())?;
            let (admission, transient) = admit_behavior(s, owner, initial, move |_, _, _| {
                Ok::<_, ()>(async move {
                    let _ = wait.await;
                    effect.fetch_add(1, Ordering::SeqCst);
                    vec![b'x'; cap.get()]
                })
            })
            .await?;
            let Admission::Fresh(id) = admission else {
                return Err("not fresh".into());
            };
            assert!(transient.is_none());
            let token = CancellationToken::new();
            let contract = policy(cap.get(), false)?.contract().clone();
            let grant =
                s.retained_result_reader(owner, None, id.clone(), contract.clone(), token.clone())?;
            assert_eq!(grant.read().await?, RetainedStatus::Pending);
            let (replayed, channel) = admit_behavior(
                s,
                owner,
                retained("key", "new", None, cap.get())?,
                |_, _, _| Ok::<_, ()>(std::future::ready(Vec::new())),
            )
            .await?;
            assert_eq!(replayed, Admission::Replay(id.clone()));
            assert!(channel.is_none());
            let mismatch = admit_behavior(
                s,
                owner,
                retained("key", "different", None, 3)?,
                |_, _, _| Ok::<_, ()>(std::future::ready(Vec::new())),
            )
            .await;
            assert!(matches!(mismatch, Err(SupervisionError::Conflict)));
            go.send(()).map_err(|()| "did not start")?;
            assert_eq!(terminal(s, owner, &id).await?, Outcome::Completed);
            assert_eq!(
                grant.read().await?,
                RetainedStatus::Ready(vec![b'x'; cap.get()])
            );
            let exact = request("key", "run", None)?.with_retention(policy(cap.get(), false)?)?;
            assert!(matches!(
                s.retained_submission_reader(owner, &exact, CancellationToken::new())?
                    .read()
                    .await?,
                RetainedStatus::Ready(_)
            ));
            let conflicting = Submission::new(
                None,
                RequestKey::new("key")?,
                Fingerprint::new("different")?,
                id.clone(),
            )
            .with_retention(policy(cap.get(), false)?)?;
            let reader =
                s.retained_submission_reader(owner, &conflicting, CancellationToken::new())?;
            assert!(matches!(
                reader.read().await,
                Err(SupervisionError::Missing)
            ));
            let wrong_policy =
                request("key", "run", None)?.with_retention(policy(cap.get() - 1, false)?)?;
            let reader =
                s.retained_submission_reader(owner, &wrong_policy, CancellationToken::new())?;
            assert!(matches!(
                reader.read().await,
                Err(SupervisionError::Missing)
            ));
            token.cancel();
            assert!(matches!(grant.read().await, Err(SupervisionError::Missing)));
            let wrong = s.retained_result_reader(
                owner,
                None,
                id,
                ResultContract::new("other", NonZeroU32::MIN)?,
                CancellationToken::new(),
            )?;
            assert!(matches!(wrong.read().await, Err(SupervisionError::Missing)));
            assert_eq!(counter.load(Ordering::SeqCst), 1);
            Ok(())
        },
    )
    .await
}

#[tokio::test]
async fn close_releases_only_session_result_capacity_and_preserves_terminal_evidence() -> Test {
    let cap = NonZeroUsize::new(32).ok_or("cap")?;
    with_runtime(
        Memory::with_result_limits(cap, cap)?,
        2,
        async |s, owner| {
            let session = s
                .create(
                    owner,
                    &RequestKey::new("session")?,
                    &Fingerprint::new("session")?,
                    &SessionId::new("session")?,
                )
                .await?;
            let (admission, _) = admit_behavior(
                s,
                owner,
                retained("k", "e", Some(session.clone()), 32)?,
                |_, _, _| Ok::<_, ()>(std::future::ready(vec![17])),
            )
            .await?;
            let Admission::Fresh(id) = admission else {
                return Err("not fresh".into());
            };
            assert_eq!(terminal(s, owner, &id).await?, Outcome::Completed);
            let reader = s.retained_result_reader(
                owner,
                Some(session.clone()),
                id.clone(),
                policy(32, true)?.contract().clone(),
                CancellationToken::new(),
            )?;
            assert_eq!(reader.read().await?, RetainedStatus::Ready(vec![17]));
            let effects = Arc::new(AtomicUsize::new(0));
            let count = effects.clone();
            let rejected =
                admit_behavior(s, owner, retained("k2", "e2", None, 1)?, move |_, _, _| {
                    count.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, ()>(std::future::ready(Vec::new()))
                })
                .await;
            assert!(matches!(rejected, Err(SupervisionError::Limit)));
            assert_eq!(effects.load(Ordering::SeqCst), 0);
            s.close(owner, &session).await?;
            assert!(matches!(
                reader.read().await,
                Err(SupervisionError::Missing)
            ));
            assert_eq!(terminal(s, owner, &id).await?, Outcome::Completed);
            let (admission, _) =
                admit_behavior(s, owner, retained("k2", "e2", None, 32)?, |_, _, _| {
                    Ok::<_, ()>(std::future::ready(Vec::new()))
                })
                .await?;
            let Admission::Fresh(id) = admission else {
                return Err("not fresh".into());
            };
            assert_eq!(terminal(s, owner, &id).await?, Outcome::Completed);
            Ok(())
        },
    )
    .await
}

#[tokio::test]
async fn missing_capacity_fails_before_binding_and_no_body_never_authorizes_retry() -> Test {
    with_runtime(Memory::new(), 2, async |s, owner| {
        let effects = Arc::new(AtomicUsize::new(0));
        let count = effects.clone();
        let answer = admit_behavior(s, owner, retained("k", "e", None, 1)?, move |_, _, _| {
            count.fetch_add(1, Ordering::SeqCst);
            Ok::<_, ()>(std::future::ready(Vec::new()))
        })
        .await;
        assert!(matches!(answer, Err(SupervisionError::Unsupported)));
        assert_eq!(effects.load(Ordering::SeqCst), 0);
        Ok(())
    })
    .await?;
    let cap = NonZeroUsize::MIN;
    with_runtime(
        Memory::with_result_limits(cap, cap)?,
        2,
        async |s, owner| {
            let (admitted, _) =
                admit_behavior(s, owner, retained("k", "e", None, 1)?, |_, _, _| {
                    Ok::<_, ()>(std::future::ready(vec![1, 2]))
                })
                .await?;
            let Admission::Fresh(id) = admitted else {
                return Err("not fresh".into());
            };
            assert_eq!(terminal(s, owner, &id).await?, Outcome::Indeterminate);
            let reader = s.retained_result_reader(
                owner,
                None,
                id.clone(),
                policy(1, false)?.contract().clone(),
                CancellationToken::new(),
            )?;
            assert_eq!(
                reader.read().await?,
                RetainedStatus::Unavailable(Outcome::Indeterminate)
            );
            let (replay, _) =
                admit_behavior(s, owner, retained("k", "other", None, 1)?, |_, _, _| {
                    Ok::<_, ()>(std::future::ready(vec![1]))
                })
                .await?;
            assert_eq!(replay, Admission::Replay(id));
            let (next, _) =
                admit_behavior(s, owner, retained("next", "other", None, 1)?, |_, _, _| {
                    Ok::<_, ()>(std::future::ready(vec![1]))
                })
                .await?;
            let Admission::Fresh(id) = next else {
                return Err("reservation was not released".into());
            };
            assert_eq!(terminal(s, owner, &id).await?, Outcome::Completed);
            Ok(())
        },
    )
    .await
}
