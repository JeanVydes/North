//! Shared storage behavioral oracle, compiled against only public contracts.
//! Mount this module in each adapter test with its published Norte SDK crate
//! in scope as `scenario_sdk`. Do not fork backend expectations.
mod cancellation;
mod identity;

use std::num::NonZeroUsize;

use super::scenario_sdk::{StreamEvent, Usage};

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

use north_runtime::{
    Admission, Change, Cursor, ExecutionId, Fingerprint, Observation, Outcome, Owner, PrincipalId,
    RequestKey, ScopeId, SessionId, SessionKind, Snapshot, State, Store, StoreError, Submission,
    recover,
};

fn owner(scope: &str) -> Check<Owner> {
    Ok(Owner::new(
        PrincipalId::new("reader")?,
        ScopeId::new(scope)?,
    ))
}

fn request(
    session: Option<SessionId>,
    key: &str,
    digest: &str,
    candidate: &str,
) -> Check<Submission> {
    Ok(Submission::new(
        session,
        RequestKey::new(key)?,
        Fingerprint::new(digest)?,
        ExecutionId::new(candidate)?,
    ))
}

/// Runs against an empty store. No backend-specific inspection.
pub async fn assert_store_contract<S: Store>(store: &S) -> Check {
    let alice = owner("alice")?;
    let bob = owner("bob")?;
    let session = SessionId::new("session")?;
    let key = RequestKey::new("create")?;
    let fp = Fingerprint::new("session-identity")?;
    assert_eq!(store.create(&alice, &key, &fp, &session).await?, session);
    let typed_key = RequestKey::new("create-agent")?;
    let typed_fp = SessionKind::Agent.bind(&Fingerprint::new("typed-session")?)?;
    let typed = SessionId::new("typed-session")?;
    assert_eq!(
        store.create(&alice, &typed_key, &typed_fp, &typed).await?,
        typed
    );
    assert_eq!(
        store.session_kind(&alice, &typed).await?,
        Some(SessionKind::Agent)
    );
    assert_eq!(store.session_kind(&bob, &typed).await?, None);
    let req = request(Some(session.clone()), "ask", "exact", "work")?;
    let id = req.execution();
    assert_eq!(store.receipt(&alice, &req).await?, None);
    assert_eq!(
        store.admit(&alice, &req).await?,
        Admission::Fresh(id.clone())
    );
    assert!(store.belongs_to_session(&alice, id, &session).await?);
    assert_hidden(store, &bob, &session, &req).await?;
    assert_replay(store, &alice, &session, id).await?;
    assert!(matches!(
        store.close(&alice, &session).await,
        Err(StoreError::Conflict)
    ));
    assert_eq!(store.snapshot(&alice, id).await?, Snapshot::admitted());
    race_and_settle(store, &alice, id).await?;
    assert_eq!(store.receipt(&alice, &req).await?, Some(id.clone()));
    store.close(&alice, &session).await?;
    store.close(&alice, &session).await?;
    assert!(!store.belongs_to_session(&alice, id, &session).await?);
    assert!(matches!(
        store.receipt(&alice, &req).await,
        Err(StoreError::Missing)
    ));
    assert!(matches!(
        store.admit(&alice, &req).await,
        Err(StoreError::Missing)
    ));
    assert!(matches!(
        store.create(&alice, &key, &fp, &session).await,
        Err(StoreError::Conflict)
    ));
    reconcile(store, &alice, &bob).await?;
    cancellation::assert_contract(store, &alice, &bob).await?;
    identity::assert_exact_identity(store).await
}

async fn assert_hidden<S: Store>(
    store: &S,
    outsider: &Owner,
    session: &SessionId,
    req: &Submission,
) -> Check {
    let id = req.execution();
    assert!(!store.exists(outsider, session).await?);
    assert!(!store.belongs_to_session(outsider, id, session).await?);
    assert!(matches!(
        store.close(outsider, session).await,
        Err(StoreError::Missing)
    ));
    assert!(matches!(
        store.receipt(outsider, req).await,
        Err(StoreError::Missing)
    ));
    assert!(matches!(
        store.admit(outsider, req).await,
        Err(StoreError::Missing)
    ));
    assert!(matches!(
        store.snapshot(outsider, id).await,
        Err(StoreError::Missing)
    ));
    Ok(())
}

async fn assert_replay<S: Store>(
    store: &S,
    owner: &Owner,
    session: &SessionId,
    id: &ExecutionId,
) -> Check {
    let same = request(Some(session.clone()), "ask", "exact", "other")?;
    let altered = request(Some(session.clone()), "ask", "altered", "other")?;
    let ungrouped = request(None, "ask", "exact", "other")?;
    let stranger = Owner::new(PrincipalId::new("stranger")?, owner.scope().clone());
    assert_hidden(store, &stranger, session, &same).await?;
    assert_eq!(store.receipt(owner, &ungrouped).await?, None);
    assert_eq!(store.receipt(owner, &same).await?, Some(id.clone()));
    assert!(matches!(
        store.receipt(owner, &altered).await,
        Err(StoreError::Conflict)
    ));
    assert!(matches!(
        store.admit(owner, &altered).await,
        Err(StoreError::Conflict)
    ));
    assert_eq!(
        store.admit(owner, &same).await?,
        Admission::Replay(id.clone())
    );
    assert!(matches!(
        store.snapshot(owner, same.execution()).await,
        Err(StoreError::Missing)
    ));
    Ok(())
}

async fn race_and_settle<S: Store>(store: &S, owner: &Owner, id: &ExecutionId) -> Check {
    let first = Snapshot::admitted();
    let started = store
        .change(owner, id, first.revision(), Change::Start)
        .await?;
    assert!(matches!(
        store
            .change(owner, id, first.revision(), Change::Start)
            .await,
        Err(StoreError::Conflict)
    ));
    assert_eq!(store.snapshot(owner, id).await?, started);
    let delta = StreamEvent::TextDelta {
        index: 0,
        text: "partial".to_owned(),
    };
    let progress = store
        .change(
            owner,
            id,
            started.revision(),
            Change::Observe(Box::new(delta.clone())),
        )
        .await?;
    let cancelling = store.request_cancel(owner, id).await?;
    assert_eq!(cancelling.state(), State::Cancelling);
    assert_eq!(cancelling.cursor(), progress.cursor());
    let mut usage = Usage::default();
    usage.input_tokens = Some(0);
    let progress = store
        .change(
            owner,
            id,
            cancelling.revision(),
            Change::Observe(Box::new(StreamEvent::Usage(usage.clone()))),
        )
        .await?;
    let settle = || Change::Settle(Outcome::Completed);
    assert!(matches!(
        store
            .change(owner, id, cancelling.revision(), settle())
            .await,
        Err(StoreError::Conflict)
    ));
    let done = store
        .change(owner, id, progress.revision(), settle())
        .await?;
    assert_eq!(done.state(), State::Terminal(Outcome::Completed));
    assert_eq!(done.usage().input_tokens, Some(0));
    assert_eq!(done.usage().output_tokens, None);
    assert!(matches!(
        store.change(owner, id, done.revision(), settle()).await,
        Err(StoreError::Conflict)
    ));
    assert_eq!(store.snapshot(owner, id).await?, done);
    assert_observations(store, owner, id, delta, usage, done.cursor()).await
}

async fn assert_observations<S: Store>(
    store: &S,
    owner: &Owner,
    id: &ExecutionId,
    delta: StreamEvent,
    usage: Usage,
    final_cursor: Cursor,
) -> Check {
    let mut after = Cursor::new(0);
    for event in [
        Observation::Started,
        Observation::Inference(Box::new(delta)),
        Observation::Inference(Box::new(StreamEvent::Usage(usage))),
        Observation::Terminal(Outcome::Completed),
    ] {
        let observed = store
            .next(owner, id, after)
            .await?
            .ok_or("expected observation")?;
        assert_eq!(
            store
                .next(owner, id, after)
                .await?
                .ok_or("expected observation")?,
            observed
        );
        assert_eq!(observed.0.get().checked_sub(1), Some(after.get()));
        assert_eq!(observed.1, event);
        after = observed.0;
    }
    assert_eq!(after, final_cursor);
    assert!(store.next(owner, id, after).await?.is_none());
    assert!(matches!(
        store.next(owner, id, Cursor::new(5)).await,
        Err(StoreError::Conflict)
    ));
    Ok(())
}

async fn reconcile<S: Store>(store: &S, alice: &Owner, bob: &Owner) -> Check {
    let sent = request(None, "one", "exact", "sent")?;
    let waiting = request(None, "two", "different", "waiting")?;
    for (owner, req) in [(alice, &sent), (alice, &waiting), (bob, &sent)] {
        assert_eq!(store.receipt(owner, req).await?, None);
        assert_eq!(
            store.admit(owner, req).await?,
            Admission::Fresh(req.execution().clone())
        );
    }
    let initial = Snapshot::admitted();
    let active = store
        .change(alice, sent.execution(), initial.revision(), Change::Start)
        .await?;
    assert!(matches!(
        recover(store, alice, NonZeroUsize::MIN).await,
        Err(StoreError::Limit)
    ));
    assert_eq!(store.snapshot(alice, sent.execution()).await?, active);
    assert_eq!(store.snapshot(alice, waiting.execution()).await?, initial);
    let bound = NonZeroUsize::new(2).ok_or("invalid bound")?;
    recover(store, alice, bound).await?;
    recover(store, alice, bound).await?;
    for (req, outcome) in [
        (&sent, Outcome::Indeterminate),
        (&waiting, Outcome::Cancelled),
    ] {
        assert_eq!(
            store.snapshot(alice, req.execution()).await?.state(),
            State::Terminal(outcome)
        );
        assert_eq!(
            store.receipt(alice, req).await?,
            Some(req.execution().clone())
        );
        assert_eq!(
            store.admit(alice, req).await?,
            Admission::Replay(req.execution().clone())
        );
    }
    assert_eq!(store.snapshot(bob, sent.execution()).await?, initial);
    Ok(())
}
