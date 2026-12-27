//! Capacity exhaustion and no-body failure tests for retained results.
use super::*;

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
            let effects = Arc::new(AtomicUsize::new(0));
            let count = effects.clone();
            let (admitted, _) =
                admit_behavior(s, owner, retained("k", "e", None, 1)?, move |_, _, _| {
                    count.fetch_add(1, Ordering::SeqCst);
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
            // Encoding failed after the effect ran once; the replay and the
            // unavailable read never re-execute it.
            assert_eq!(effects.load(Ordering::SeqCst), 1);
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

/// Concurrent retries of one exact submission must reserve capacity once
/// and execute the effect once: one Fresh admission, every other attempt
/// reconciles to the same execution, and the effect counter stays at one.
#[tokio::test]
async fn concurrent_retries_reserve_once_and_execute_effect_once() -> Test {
    let cap = NonZeroUsize::new(4096).ok_or("cap")?;
    with_runtime(
        Memory::with_result_limits(cap, cap)?,
        8,
        async |s, owner| {
            let effects = Arc::new(AtomicUsize::new(0));
            let mut handles = Vec::new();
            for _ in 0..8 {
                let sup = s.clone();
                let own = owner.clone();
                let fx = Arc::clone(&effects);
                handles.push(tokio::spawn(async move {
                    let request =
                        retained("k", "e", None, 64).map_err(|error| error.to_string())?;
                    let (admission, _) = admit_behavior(&sup, &own, request, move |_, _, _| {
                        let fx = Arc::clone(&fx);
                        Ok::<_, ()>(async move {
                            fx.fetch_add(1, Ordering::SeqCst);
                            vec![1, 2]
                        })
                    })
                    .await
                    .map_err(|error| error.to_string())?;
                    Ok::<crate::Admission, String>(admission)
                }));
            }
            let mut fresh = 0usize;
            let mut id: Option<crate::ExecutionId> = None;
            for handle in handles {
                match handle.await?? {
                    crate::Admission::Fresh(execution) => {
                        fresh += 1;
                        id = Some(execution);
                    }
                    crate::Admission::Replay(execution) => {
                        assert!(id.as_ref().is_none_or(|known| known == &execution));
                        id = Some(execution);
                    }
                }
            }
            assert_eq!(fresh, 1);
            let id = id.ok_or("missing execution")?;
            assert_eq!(terminal(s, owner, &id).await?, Outcome::Completed);
            assert_eq!(effects.load(Ordering::SeqCst), 1);
            Ok(())
        },
    )
    .await?;
    Ok(())
}

/// Concurrent retained reads are non-destructive: every authorized reader
/// receives the original bytes, and a later read still succeeds.
#[tokio::test]
async fn concurrent_reads_are_non_destructive() -> Test {
    let cap = NonZeroUsize::new(4096).ok_or("cap")?;
    with_runtime(
        Memory::with_result_limits(cap, cap)?,
        4,
        async |s, owner| {
            let (admitted, _) =
                admit_behavior(s, owner, retained("k", "e", None, 64)?, |_, _, _| {
                    Ok::<_, ()>(std::future::ready(vec![1, 2]))
                })
                .await?;
            let crate::Admission::Fresh(id) = admitted else {
                return Err("not fresh".into());
            };
            assert_eq!(terminal(s, owner, &id).await?, Outcome::Completed);
            let contract = policy(64, false)?.contract().clone();
            let mut handles = Vec::new();
            for _ in 0..8 {
                let sup = s.clone();
                let own = owner.clone();
                let exec = id.clone();
                let contract = contract.clone();
                handles.push(tokio::spawn(async move {
                    let reader = sup
                        .retained_result_reader(
                            &own,
                            None,
                            exec,
                            contract,
                            CancellationToken::new(),
                        )
                        .map_err(|error| error.to_string())?;
                    reader.read().await.map_err(|error| error.to_string())
                }));
            }
            for handle in handles {
                assert_eq!(handle.await??, RetainedStatus::Ready(vec![1, 2]));
            }
            let reader = s.retained_result_reader(
                owner,
                None,
                id,
                policy(64, false)?.contract().clone(),
                CancellationToken::new(),
            )?;
            assert_eq!(reader.read().await?, RetainedStatus::Ready(vec![1, 2]));
            Ok(())
        },
    )
    .await?;
    Ok(())
}
