//! Cancellation uses the current state, never a revision supplied by a client.
use super::{
    Admission, Change, Check, Cursor, ExecutionId, Observation, Outcome, Owner, Snapshot, State,
    Store, StoreError, StreamEvent, request,
};

pub(super) async fn assert_contract<S: Store>(store: &S, owner: &Owner, other: &Owner) -> Check {
    let early = admitted(store, owner, "cancel-before-start").await?;
    let unrelated = admitted(store, owner, "unrelated-to-cancel").await?;
    let active = store
        .change(
            owner,
            &unrelated,
            Snapshot::admitted().revision(),
            Change::Start,
        )
        .await?;
    assert!(matches!(
        store.request_cancel(other, &early).await,
        Err(StoreError::Missing)
    ));
    let done = store.request_cancel(owner, &early).await?;
    assert_eq!(done.state(), State::Terminal(Outcome::Cancelled));
    assert_eq!(done.revision().get(), 1);
    assert_eq!(
        store.next(owner, &early, Cursor::new(0)).await?,
        Some((done.cursor(), Observation::Terminal(Outcome::Cancelled)))
    );
    assert!(matches!(
        store
            .change(
                owner,
                &early,
                Snapshot::admitted().revision(),
                Change::Start
            )
            .await,
        Err(StoreError::Conflict)
    ));
    assert_eq!(store.request_cancel(owner, &early).await?, done);
    assert_eq!(store.snapshot(owner, &unrelated).await?, active);

    let settled = store
        .change(
            owner,
            &unrelated,
            active.revision(),
            Change::Settle(Outcome::Completed),
        )
        .await?;
    assert_eq!(store.request_cancel(owner, &unrelated).await?, settled);

    let racing = admitted(store, owner, "cancel-during-observation").await?;
    let started = store
        .change(
            owner,
            &racing,
            Snapshot::admitted().revision(),
            Change::Start,
        )
        .await?;
    race_observation(store, owner, &racing, &started).await
}

async fn admitted<S: Store>(store: &S, owner: &Owner, key: &str) -> Check<ExecutionId> {
    let work = request(None, key, "cancel-contract", key)?;
    assert_eq!(
        store.admit(owner, &work).await?,
        Admission::Fresh(work.execution().clone())
    );
    Ok(work.execution().clone())
}

async fn race_observation<S: Store>(
    store: &S,
    owner: &Owner,
    id: &ExecutionId,
    started: &Snapshot,
) -> Check {
    let ready = tokio::sync::Barrier::new(2);
    let (observed, cancelled) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(
            async {
                ready.wait().await;
                store
                    .change(
                        owner,
                        id,
                        started.revision(),
                        Change::Observe(Box::new(StreamEvent::TextDelta {
                            index: 0,
                            text: "concurrent".into(),
                        })),
                    )
                    .await
            },
            async {
                ready.wait().await;
                store.request_cancel(owner, id).await
            },
        )
    })
    .await?;
    let cancelling = cancelled?;
    assert_eq!(cancelling.state(), State::Cancelling);
    match observed {
        Ok(progress) => {
            assert_eq!(
                cancelling.revision().get().checked_sub(1),
                Some(progress.revision().get())
            );
            assert_eq!(cancelling.cursor(), progress.cursor());
        }
        Err(StoreError::Conflict) => {
            assert_eq!(cancelling.cursor(), started.cursor());
            assert_eq!(
                cancelling.revision().get().checked_sub(1),
                Some(started.revision().get())
            );
        }
        Err(error) => return Err(error.into()),
    }
    assert_eq!(store.request_cancel(owner, id).await?, cancelling);
    assert!(matches!(
        store
            .change(
                owner,
                id,
                started.revision(),
                Change::Settle(Outcome::Completed)
            )
            .await,
        Err(StoreError::Conflict)
    ));
    let settled = store
        .change(
            owner,
            id,
            cancelling.revision(),
            Change::Settle(Outcome::Cancelled),
        )
        .await?;
    assert_eq!(store.request_cancel(owner, id).await?, settled);
    assert_eq!(store.next(owner, id, settled.cursor()).await?, None);
    Ok(())
}
