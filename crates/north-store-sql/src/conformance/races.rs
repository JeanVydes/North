//! Shared races through the production Store contract on each engine.
use north_runtime::{
    Admission, Change, Cursor, ExecutionId, Fingerprint, Observation, Outcome, Owner, PrincipalId,
    RequestKey, Revision, ScopeId, SessionId, Snapshot, Store, StoreError, Submission,
};
use std::{future::Future, time::Duration};
use tokio::sync::Barrier;

use super::Test;

async fn race<A, B>(a: impl Future<Output = A>, b: impl Future<Output = B>) -> (A, B) {
    let ready = Barrier::new(2);
    tokio::join!(
        async {
            ready.wait().await;
            a.await
        },
        async {
            ready.wait().await;
            b.await
        },
    )
}

fn request(
    session: Option<SessionId>,
    key: &str,
    fingerprint: &str,
    id: &str,
) -> Result<Submission, north_runtime::InvalidInput> {
    Ok(Submission::new(
        session,
        RequestKey::new(key)?,
        Fingerprint::new(fingerprint)?,
        ExecutionId::new(id)?,
    ))
}

pub(super) async fn verify<S: Store>(store: &S) -> Test {
    let owner = Owner::new(
        PrincipalId::new("contract-races")?,
        ScopeId::new("isolated")?,
    );
    tokio::time::timeout(Duration::from_secs(15), async {
        replay_and_cas(store, &owner).await?;
        conflicting_requests(store, &owner).await?;
        close_admit(store, &owner).await
    })
    .await?
}

async fn replay_and_cas<S: Store>(store: &S, owner: &Owner) -> Test {
    let left = request(None, "replay", "exact", "left")?;
    let right = request(None, "replay", "exact", "right")?;
    let (a, b) = race(store.admit(owner, &left), store.admit(owner, &right)).await;
    let (id, other) = match (a?, b?) {
        (Admission::Fresh(id), Admission::Replay(replay)) => {
            assert_eq!(&id, left.execution());
            assert_eq!(id, replay);
            (id, right.execution())
        }
        (Admission::Replay(replay), Admission::Fresh(id)) => {
            assert_eq!(&id, right.execution());
            assert_eq!(id, replay);
            (id, left.execution())
        }
        _ => return Err("expected exactly one fresh admission and one replay".into()),
    };
    assert_eq!(store.receipt(owner, &left).await?, Some(id.clone()));
    assert_eq!(store.receipt(owner, &right).await?, Some(id.clone()));
    assert!(matches!(
        store.snapshot(owner, other).await,
        Err(StoreError::Missing)
    ));
    let initial = Snapshot::admitted();
    assert_eq!(store.snapshot(owner, &id).await?, initial);
    let start = || store.change(owner, &id, initial.revision(), Change::Start);
    let (a, b) = race(start(), start()).await;
    let active = match (a, b) {
        (Ok(snapshot), Err(StoreError::Conflict)) | (Err(StoreError::Conflict), Ok(snapshot)) => {
            snapshot
        }
        _ => return Err("expected one Start CAS and one stale revision".into()),
    };
    assert_eq!(active.revision(), Revision::new(1));
    assert_eq!(store.snapshot(owner, &id).await?, active);
    assert_eq!(
        store.next(owner, &id, Cursor::new(0)).await?,
        Some((Cursor::new(1), Observation::Started))
    );
    assert_eq!(store.next(owner, &id, Cursor::new(1)).await?, None);

    let settle = |outcome| store.change(owner, &id, active.revision(), Change::Settle(outcome));
    let (a, b) = race(settle(Outcome::Completed), settle(Outcome::Failed)).await;
    let (terminal, outcome) = match (a, b) {
        (Ok(snapshot), Err(StoreError::Conflict)) => (snapshot, Outcome::Completed),
        (Err(StoreError::Conflict), Ok(snapshot)) => (snapshot, Outcome::Failed),
        _ => return Err("expected one terminal CAS and one stale revision".into()),
    };
    assert_eq!(terminal.revision(), Revision::new(2));
    assert_eq!(store.snapshot(owner, &id).await?, terminal);
    assert_eq!(
        store.next(owner, &id, Cursor::new(1)).await?,
        Some((Cursor::new(2), Observation::Terminal(outcome)))
    );
    assert_eq!(store.next(owner, &id, Cursor::new(2)).await?, None);
    Ok(())
}

async fn conflicting_requests<S: Store>(store: &S, owner: &Owner) -> Test {
    let left = request(None, "conflict", "left", "conflict-left")?;
    let right = request(None, "conflict", "right", "conflict-right")?;
    let (a, b) = race(store.admit(owner, &left), store.admit(owner, &right)).await;
    let (id, winner, loser) = match (a, b) {
        (Ok(Admission::Fresh(id)), Err(StoreError::Conflict)) => (id, &left, &right),
        (Err(StoreError::Conflict), Ok(Admission::Fresh(id))) => (id, &right, &left),
        _ => return Err("expected one fresh admission and one fingerprint conflict".into()),
    };
    assert_eq!(&id, winner.execution());
    assert_eq!(store.receipt(owner, winner).await?, Some(id));
    assert!(matches!(
        store.receipt(owner, loser).await,
        Err(StoreError::Conflict)
    ));
    assert!(matches!(
        store.snapshot(owner, loser.execution()).await,
        Err(StoreError::Missing)
    ));
    Ok(())
}

async fn close_admit<S: Store>(store: &S, owner: &Owner) -> Test {
    let session = SessionId::new("race-session")?;
    assert_eq!(
        store
            .create(
                owner,
                &RequestKey::new("create-race")?,
                &Fingerprint::new("create")?,
                &session
            )
            .await?,
        session
    );
    let req = request(
        Some(session.clone()),
        "session-run",
        "run",
        "session-execution",
    )?;
    let (closed, admitted) = race(store.close(owner, &session), store.admit(owner, &req)).await;
    match (closed, admitted) {
        (Ok(()), Err(StoreError::Missing)) => {
            assert!(!store.exists(owner, &session).await?);
            assert!(matches!(
                store.receipt(owner, &req).await,
                Err(StoreError::Missing)
            ));
            assert!(matches!(
                store.snapshot(owner, req.execution()).await,
                Err(StoreError::Missing)
            ));
        }
        (Err(StoreError::Conflict), Ok(Admission::Fresh(id))) => {
            assert_eq!(&id, req.execution());
            assert!(store.exists(owner, &session).await?);
            assert!(store.belongs_to_session(owner, &id, &session).await?);
            assert_eq!(store.snapshot(owner, &id).await?, Snapshot::admitted());
            assert_eq!(store.receipt(owner, &req).await?, Some(id));
        }
        _ => return Err("admission and session close did not serialize".into()),
    }
    Ok(())
}
