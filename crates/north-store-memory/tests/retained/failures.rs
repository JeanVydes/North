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
