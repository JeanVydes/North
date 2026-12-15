use super::*;

#[tokio::test]
async fn committed_observation_quota_is_not_a_drain_failure() -> Check {
    let (who, provider, calls) = fixture()?;
    let generation = ModelRequest::new(provider.model.clone(), vec![Message::user("fragmented")]);
    let binding = BoundModel::new(Arc::new(provider), [1; 32]);
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::MIN;
    let (runtime, worker) = Supervisor::start(Memory::new(), &who, cap, cap, stop.clone()).await?;
    let id = runtime
        .submit(
            &who,
            request("original")?,
            binding.clone(),
            generation.clone(),
        )
        .await?;
    let reader = runtime.observations();
    let terminal = tokio::time::timeout(
        Duration::from_secs(5),
        reader.next(&who, &id, Cursor::new(257)),
    )
    .await??;
    assert_eq!(
        terminal,
        Some((
            Cursor::new(258),
            Observation::Terminal(Outcome::Indeterminate)
        ))
    );
    assert_eq!(
        runtime
            .submit(&who, request("retry")?, binding, generation)
            .await?,
        id
    );
    stop.cancel();
    let failure = tokio::time::timeout(Duration::from_secs(5), worker)
        .await??
        .err()
        .ok_or("missing quota diagnostic")?;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(matches!(failure, SupervisionError::ObservationLimit));
    assert!(failure.is_settled_inference_failure());
    assert!(!SupervisionError::<std::io::Error>::Limit.is_settled_inference_failure());
    assert!(!SupervisionError::Store(std::io::Error::other("disk")).is_settled_inference_failure());
    Ok(())
}
