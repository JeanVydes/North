//! Shared storage behavioral oracle, compiled against only public contracts.
//! Mount this module in each adapter test with its published Norte SDK crate
//! in scope as `scenario_sdk`. Do not fork backend expectations.
use std::num::NonZeroUsize;

use super::scenario_sdk::{StreamEvent, Usage};

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

use north_runtime::{
    Admission, Change, Cursor, ExecutionId, Fingerprint, Observation, Outcome, Owner, PrincipalId,
    RequestKey, ScopeId, SessionId, Snapshot, State, Store, StoreError, Submission, recover,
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
pub fn assert_store_contract<S: Store>(store: &S) -> Check {
    let alice = owner("alice")?;
    let bob = owner("bob")?;
    let session = SessionId::new("session")?;
    let key = RequestKey::new("create")?;
    let fp = Fingerprint::new("session-identity")?;
    assert_eq!(store.create(&alice, &key, &fp, &session)?, session);
    let req = request(Some(session.clone()), "ask", "exact", "work")?;
    let id = req.execution();
    assert_eq!(store.receipt(&alice, &req)?, None);
    assert_eq!(store.admit(&alice, &req)?, Admission::Fresh(id.clone()));
    assert!(store.belongs_to_session(&alice, id, &session)?);
    assert_hidden(store, &bob, &session, &req)?;
    assert_replay(store, &alice, &session, id)?;
    assert!(matches!(
        store.close(&alice, &session),
        Err(StoreError::Conflict)
    ));
    assert_eq!(store.snapshot(&alice, id)?, Snapshot::admitted());
    race_and_settle(store, &alice, id)?;
    assert_eq!(store.receipt(&alice, &req)?, Some(id.clone()));
    store.close(&alice, &session)?;
    store.close(&alice, &session)?;
    assert!(!store.belongs_to_session(&alice, id, &session)?);
    assert!(matches!(
        store.receipt(&alice, &req),
        Err(StoreError::Missing)
    ));
    assert!(matches!(
        store.admit(&alice, &req),
        Err(StoreError::Missing)
    ));
    assert!(matches!(
        store.create(&alice, &key, &fp, &session),
        Err(StoreError::Conflict)
    ));
    reconcile(store, &alice, &bob)?;
    assert_exact_identity(store)
}

fn assert_exact_identity<S: Store>(store: &S) -> Check {
    // Domain identifiers compare exact bytes, not collated text.
    for (left, right) in [("Case", "case"), ("caf\u{e9}", "cafe\u{301}")] {
        let who = owner(left)?;
        let other_scope = owner(right)?;
        let other_principal = Owner::new(PrincipalId::new("Reader")?, who.scope().clone());
        let session = SessionId::new(left)?;
        let other_session = SessionId::new(right)?;
        for name in [&session, &other_session] {
            let key = RequestKey::new(name.as_str())?;
            let fp = Fingerprint::new("exact")?;
            assert_eq!(store.create(&who, &key, &fp, name)?, *name);
        }
        let scoped = request(Some(session.clone()), left, "exact", left)?;
        let unscoped = request(None, left, "exact", right)?;
        let other_key = request(None, right, "exact", "different-request")?;
        for req in [&scoped, &unscoped, &other_key] {
            assert_eq!(store.receipt(&who, req)?, None);
            assert_eq!(
                store.admit(&who, req)?,
                Admission::Fresh(req.execution().clone())
            );
        }
        for req in [&scoped, &unscoped, &other_key] {
            assert_eq!(store.receipt(&who, req)?, Some(req.execution().clone()));
        }
        assert!(store.belongs_to_session(&who, scoped.execution(), &session)?);
        assert!(!store.belongs_to_session(&who, scoped.execution(), &other_session)?);
        assert!(!store.belongs_to_session(&who, unscoped.execution(), &session)?);
        for outsider in [&other_scope, &other_principal] {
            assert_hidden(store, outsider, &session, &scoped)?;
            assert_eq!(store.receipt(outsider, &unscoped)?, None);
        }
    }
    Ok(())
}

fn assert_hidden<S: Store>(
    store: &S,
    outsider: &Owner,
    session: &SessionId,
    req: &Submission,
) -> Check {
    let id = req.execution();
    assert!(!store.exists(outsider, session)?);
    assert!(!store.belongs_to_session(outsider, id, session)?);
    assert!(matches!(
        store.close(outsider, session),
        Err(StoreError::Missing)
    ));
    assert!(matches!(
        store.receipt(outsider, req),
        Err(StoreError::Missing)
    ));
    assert!(matches!(
        store.admit(outsider, req),
        Err(StoreError::Missing)
    ));
    assert!(matches!(
        store.snapshot(outsider, id),
        Err(StoreError::Missing)
    ));
    Ok(())
}

fn assert_replay<S: Store>(
    store: &S,
    owner: &Owner,
    session: &SessionId,
    id: &ExecutionId,
) -> Check {
    let same = request(Some(session.clone()), "ask", "exact", "other")?;
    let altered = request(Some(session.clone()), "ask", "altered", "other")?;
    let ungrouped = request(None, "ask", "exact", "other")?;
    let stranger = Owner::new(PrincipalId::new("stranger")?, owner.scope().clone());
    assert_hidden(store, &stranger, session, &same)?;
    assert_eq!(store.receipt(owner, &ungrouped)?, None);
    assert_eq!(store.receipt(owner, &same)?, Some(id.clone()));
    assert!(matches!(
        store.receipt(owner, &altered),
        Err(StoreError::Conflict)
    ));
    assert!(matches!(
        store.admit(owner, &altered),
        Err(StoreError::Conflict)
    ));
    assert_eq!(store.admit(owner, &same)?, Admission::Replay(id.clone()));
    assert!(matches!(
        store.snapshot(owner, same.execution()),
        Err(StoreError::Missing)
    ));
    Ok(())
}

fn race_and_settle<S: Store>(store: &S, owner: &Owner, id: &ExecutionId) -> Check {
    let first = Snapshot::admitted();
    let started = store.change(owner, id, first.revision(), Change::Start)?;
    assert!(matches!(
        store.change(owner, id, first.revision(), Change::Start),
        Err(StoreError::Conflict)
    ));
    assert_eq!(store.snapshot(owner, id)?, started);
    let delta = StreamEvent::TextDelta {
        index: 0,
        text: "partial".to_owned(),
    };
    let progress = store.change(
        owner,
        id,
        started.revision(),
        Change::Observe(Box::new(delta.clone())),
    )?;
    let cancelling = store.change(owner, id, progress.revision(), Change::Cancel)?;
    assert_eq!(cancelling.state(), State::Cancelling);
    assert_eq!(cancelling.cursor(), progress.cursor());
    let mut usage = Usage::default();
    usage.input_tokens = Some(0);
    let progress = store.change(
        owner,
        id,
        cancelling.revision(),
        Change::Observe(Box::new(StreamEvent::Usage(usage.clone()))),
    )?;
    let settle = || Change::Settle(Outcome::Completed);
    assert!(matches!(
        store.change(owner, id, cancelling.revision(), settle()),
        Err(StoreError::Conflict)
    ));
    let done = store.change(owner, id, progress.revision(), settle())?;
    assert_eq!(done.state(), State::Terminal(Outcome::Completed));
    assert_eq!(done.usage().input_tokens, Some(0));
    assert_eq!(done.usage().output_tokens, None);
    assert!(matches!(
        store.change(owner, id, done.revision(), settle()),
        Err(StoreError::Conflict)
    ));
    assert_eq!(store.snapshot(owner, id)?, done);
    assert_observations(store, owner, id, delta, usage, done.cursor())
}

fn assert_observations<S: Store>(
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
            .next(owner, id, after)?
            .ok_or("expected observation")?;
        assert_eq!(
            store
                .next(owner, id, after)?
                .ok_or("expected observation")?,
            observed
        );
        assert_eq!(observed.1, event);
        after = observed.0;
    }
    assert_eq!(after, final_cursor);
    assert!(store.next(owner, id, after)?.is_none());
    assert!(matches!(
        store.next(owner, id, Cursor::new(5)),
        Err(StoreError::Conflict)
    ));
    Ok(())
}

fn reconcile<S: Store>(store: &S, alice: &Owner, bob: &Owner) -> Check {
    let sent = request(None, "one", "exact", "sent")?;
    let waiting = request(None, "two", "different", "waiting")?;
    for (owner, req) in [(alice, &sent), (alice, &waiting), (bob, &sent)] {
        assert_eq!(store.receipt(owner, req)?, None);
        assert_eq!(
            store.admit(owner, req)?,
            Admission::Fresh(req.execution().clone())
        );
    }
    let initial = Snapshot::admitted();
    let active = store.change(alice, sent.execution(), initial.revision(), Change::Start)?;
    assert!(matches!(
        recover(store, alice, NonZeroUsize::MIN),
        Err(StoreError::Limit)
    ));
    assert_eq!(store.snapshot(alice, sent.execution())?, active);
    assert_eq!(store.snapshot(alice, waiting.execution())?, initial);
    let bound = NonZeroUsize::new(2).ok_or("invalid bound")?;
    recover(store, alice, bound)?;
    recover(store, alice, bound)?;
    for (req, outcome) in [
        (&sent, Outcome::Indeterminate),
        (&waiting, Outcome::Cancelled),
    ] {
        assert_eq!(
            store.snapshot(alice, req.execution())?.state(),
            State::Terminal(outcome)
        );
        assert_eq!(store.receipt(alice, req)?, Some(req.execution().clone()));
        assert_eq!(
            store.admit(alice, req)?,
            Admission::Replay(req.execution().clone())
        );
    }
    assert_eq!(store.snapshot(bob, sent.execution())?, initial);
    Ok(())
}
