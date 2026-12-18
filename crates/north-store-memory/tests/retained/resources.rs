use super::{
    Admission, CancellationToken, Cursor, Duration, Memory, NonZeroU64, NonZeroUsize, Observation,
    Outcome, Owner, PrincipalId, ResultLifetime, RetainedStatus, RetentionPolicy, ScopeId, Test,
    admit_behavior, oneshot, policy, request, terminal, utf8, with_runtime,
};
use north_runtime::{Change, Revision, Store, StoreError, recover};

#[tokio::test]
async fn reservations_charge_exact_owner_and_total_and_recover_without_reexecution() -> Test {
    let total = NonZeroUsize::new(2).ok_or("total")?;
    let store = Memory::with_result_limits(NonZeroUsize::MIN, total)?;
    let principal = PrincipalId::new("operator")?;
    let a = Owner::new(principal.clone(), ScopeId::new("a")?);
    let b = Owner::new(principal, ScopeId::new("b")?);
    let c = Owner::new(PrincipalId::new("other")?, ScopeId::new("a")?);
    let first = request("key", "run", None)?.with_retention(policy(1, false)?)?;
    let next = request("other", "next", None)?.with_retention(policy(1, false)?)?;
    assert!(matches!(
        store.admit(&a, &first).await?,
        Admission::Fresh(_)
    ));
    assert!(matches!(
        store.admit(&a, &next).await,
        Err(StoreError::Limit)
    ));
    assert!(matches!(
        store.admit(&b, &first).await?,
        Admission::Fresh(_)
    ));
    assert!(matches!(
        store.admit(&c, &next).await,
        Err(StoreError::Limit)
    ));
    store
        .change(&a, first.execution(), Revision::new(0), Change::Start)
        .await?;
    let state = store.snapshot(&a, first.execution()).await?;
    // Retained completion cannot publish a terminal as if a body existed.
    assert!(matches!(
        store
            .change(
                &a,
                first.execution(),
                state.revision(),
                Change::Settle(Outcome::Completed)
            )
            .await,
        Err(StoreError::Conflict)
    ));
    recover(&store, &a, total).await?;
    assert_eq!(
        store
            .next(&a, first.execution(), Cursor::new(1))
            .await?
            .map(|(_, e)| e),
        Some(Observation::Terminal(Outcome::Indeterminate))
    );
    assert_eq!(
        store.admit(&a, &first).await?,
        Admission::Replay(first.execution().clone())
    );
    assert!(matches!(store.admit(&c, &next).await?, Admission::Fresh(_)));
    assert!(matches!(
        store.admit(&b, &next).await,
        Err(StoreError::Limit)
    ));
    Ok(())
}

#[tokio::test]
async fn elapsed_retention_starts_at_settlement_and_never_regrants_an_effect() -> Test {
    let cap = NonZeroUsize::MIN;
    with_runtime(
        Memory::with_result_limits(cap, cap)?,
        2,
        async |s, owner| {
            let codec = policy(1, false)?.contract().clone();
            let retention =
                RetentionPolicy::new(codec.clone(), ResultLifetime::Elapsed(NonZeroU64::MIN), cap);
            let (go, wait) = oneshot::channel();
            let submission =
                request("expiring", "original", None)?.retaining(retention.clone(), utf8)?;
            let (Admission::Fresh(id), None) =
                admit_behavior(s, owner, submission, move |_, _, _| {
                    Ok::<_, ()>(async move {
                        let _ = wait.await;
                        vec![42]
                    })
                })
                .await?
            else {
                return Err("expected fresh retained work".into());
            };
            let reader =
                s.retained_result_reader(owner, None, id.clone(), codec, CancellationToken::new())?;
            tokio::time::sleep(Duration::from_millis(5)).await;
            assert_eq!(reader.read().await?, RetainedStatus::Pending);
            go.send(()).map_err(|()| "behavior lost")?;
            assert_eq!(terminal(s, owner, &id).await?, Outcome::Completed);
            tokio::time::sleep(Duration::from_millis(5)).await;
            // No poll of the expired grant before admission: the unrelated
            // request can fit only if the authoritative quota sweep frees it.
            let new = request("other", "new", None)?.retaining(policy(1, false)?, utf8)?;
            let (Admission::Fresh(next), None) = admit_behavior(s, owner, new, |_, _, _| {
                Ok::<_, ()>(std::future::ready(vec![7]))
            })
            .await?
            else {
                return Err("expired body still charged".into());
            };
            assert_eq!(terminal(s, owner, &next).await?, Outcome::Completed);
            let (replay, transient) = admit_behavior(
                s,
                owner,
                request("expiring", "new", None)?.retaining(retention, utf8)?,
                |_, _, _| Ok::<_, ()>(std::future::ready(vec![24])),
            )
            .await?;
            assert_eq!(replay, Admission::Replay(id));
            assert!(transient.is_none());
            assert_eq!(reader.read().await?, RetainedStatus::Expired);
            Ok(())
        },
    )
    .await
}

#[tokio::test]
async fn cancellation_after_normal_return_cannot_discard_a_confirmed_result() -> Test {
    use std::{io, sync::mpsc};
    let cap = NonZeroUsize::MIN;
    with_runtime(
        Memory::with_result_limits(cap, cap)?,
        2,
        async |s, owner| {
            let submission = request("crossed", "known", None)?;
            let id = submission.execution().clone();
            let (at_codec, ready) = mpsc::sync_channel(1);
            let (release, hold) = mpsc::sync_channel(1);
            let control = s.clone();
            let caller = owner.clone();
            let target = id.clone();
            // A second test driver lets a real Store cancellation commit while
            // the synchronous codec holds private bytes, never the Store mutex.
            let controller = std::thread::spawn(move || -> io::Result<()> {
                ready
                    .recv_timeout(Duration::from_secs(2))
                    .map_err(io::Error::other)?;
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(control.cancel(&caller, &target))
                    .map_err(io::Error::other)?;
                release.send(()).map_err(io::Error::other)
            });
            let contract = policy(1, false)?;
            let reader = s.retained_result_reader(
                owner,
                None,
                id.clone(),
                contract.contract().clone(),
                CancellationToken::new(),
            )?;
            let request = submission.retaining(contract, move |value, bytes| {
                let written = utf8(value, bytes)?;
                at_codec.send(()).map_err(io::Error::other)?;
                hold.recv_timeout(Duration::from_secs(2))
                    .map_err(io::Error::other)?;
                Ok::<_, io::Error>(written)
            })?;
            let (receipt, no_duplicate) = admit_behavior(s, owner, request, |_, _, _| {
                Ok::<_, ()>(std::future::ready(vec![11]))
            })
            .await?;
            assert_eq!(receipt, Admission::Fresh(id.clone()));
            assert!(no_duplicate.is_none());
            assert_eq!(terminal(s, owner, &id).await?, Outcome::Completed);
            controller
                .join()
                .map_err(|_| "cancellation driver panicked")??;
            assert_eq!(reader.read().await?, RetainedStatus::Ready(vec![11]));
            Ok(())
        },
    )
    .await
}

#[tokio::test]
async fn cancellation_that_preempts_the_body_does_not_call_its_result_codec() -> Test {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let cap = NonZeroUsize::MIN;
    with_runtime(
        Memory::with_result_limits(cap, cap)?,
        2,
        async |s, owner| {
            let submission = request("interrupted", "unknown", None)?;
            let id = submission.execution().clone();
            let contract = policy(1, false)?;
            let reader = s.retained_result_reader(
                owner,
                None,
                id.clone(),
                contract.contract().clone(),
                CancellationToken::new(),
            )?;
            let calls = Arc::new(AtomicUsize::new(0));
            let codec_calls = calls.clone();
            let input = submission.retaining(contract, move |value, bytes| {
                codec_calls.fetch_add(1, Ordering::SeqCst);
                utf8(value, bytes)
            })?;
            let (started, ready) = oneshot::channel();
            let (receipt, _) = admit_behavior(s, owner, input, move |_, _, _| {
                Ok::<_, ()>(async move {
                    let _ = started.send(());
                    std::future::pending::<Vec<u8>>().await
                })
            })
            .await?;
            assert_eq!(receipt, Admission::Fresh(id.clone()));
            ready.await?;
            s.cancel(owner, &id).await?;
            assert_eq!(terminal(s, owner, &id).await?, Outcome::Indeterminate);
            assert_eq!(
                reader.read().await?,
                RetainedStatus::Unavailable(Outcome::Indeterminate)
            );
            assert_eq!(calls.load(Ordering::SeqCst), 0);
            Ok(())
        },
    )
    .await
}
