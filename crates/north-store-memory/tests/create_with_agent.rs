//! Integration tests for atomic, replay-safe session/agent policy binding in `Memory` and `PersistentMemory`.
use north_runtime::{
    Fingerprint, Owner, PrincipalId, RequestKey, ScopeId, SessionAgentBinding, SessionId, Store,
    StoreError,
};
use north_store_memory::{Memory, PersistentMemory};
use std::collections::BTreeSet;
use std::error::Error;

type Check<T = ()> = Result<T, Box<dyn Error>>;

fn owner() -> Check<Owner> {
    Ok(Owner::new(PrincipalId::new("p")?, ScopeId::new("s")?))
}

#[tokio::test]
async fn create_with_policy_is_atomic_and_replay_safe() -> Check {
    let store = Memory::new();
    let owner = owner()?;
    let key = RequestKey::new("k")?;
    let fp = Fingerprint::new("fp")?;
    let sid = SessionId::new("s1")?;
    let fixed = SessionAgentBinding::Fixed("build".to_owned());
    let got = store
        .create_with_policy(&owner, &key, &fp, &sid, &fixed)
        .await?;
    assert_eq!(got, sid);
    let again = store
        .create_with_policy(&owner, &key, &fp, &sid, &fixed)
        .await?;
    assert_eq!(again, sid);
    let other = SessionAgentBinding::Fixed("other".to_owned());
    let err = store
        .create_with_policy(&owner, &key, &fp, &sid, &other)
        .await;
    assert!(matches!(err, Err(StoreError::Conflict)));
    let policy = store.session_agent_policy(&owner, &sid).await?;
    assert_eq!(policy, Some(fixed));
    Ok(())
}

#[tokio::test]
async fn create_with_policy_supports_workspace_modes_and_persists() -> Check {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "policy-persist-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let owner = owner()?;
    let allow_sid = SessionId::new("ws-allow")?;
    let all_sid = SessionId::new("ws-all")?;
    let allowed: BTreeSet<String> = ["build".to_owned(), "plan".to_owned()]
        .into_iter()
        .collect();
    let allow_policy = SessionAgentBinding::WorkspaceAllowList(allowed);
    let all_policy = SessionAgentBinding::WorkspaceAllAuthorized;

    let store = PersistentMemory::open(&dir, None)?;
    store
        .create_with_policy(
            &owner,
            &RequestKey::new("k-allow")?,
            &Fingerprint::new("fp-allow")?,
            &allow_sid,
            &allow_policy,
        )
        .await?;
    store
        .create_with_policy(
            &owner,
            &RequestKey::new("k-all")?,
            &Fingerprint::new("fp-all")?,
            &all_sid,
            &all_policy,
        )
        .await?;
    let conflict = store
        .create_with_policy(
            &owner,
            &RequestKey::new("k-allow")?,
            &Fingerprint::new("fp-allow")?,
            &allow_sid,
            &all_policy,
        )
        .await;
    assert!(matches!(conflict, Err(StoreError::Conflict)));
    drop(store);

    let reopened = PersistentMemory::open(&dir, None)?;
    assert_eq!(
        reopened.session_agent_policy(&owner, &allow_sid).await?,
        Some(allow_policy)
    );
    assert_eq!(
        reopened.session_agent_policy(&owner, &all_sid).await?,
        Some(all_policy)
    );
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[tokio::test]
async fn create_with_policy_rejects_partial_replay_without_policy() -> Check {
    let store = Memory::new();
    let owner = owner()?;
    let key = RequestKey::new("k")?;
    let fp = Fingerprint::new("fp")?;
    let sid = SessionId::new("s1")?;
    store.create(&owner, &key, &fp, &sid).await?;
    let fixed = SessionAgentBinding::Fixed("build".to_owned());
    let err = store
        .create_with_policy(&owner, &key, &fp, &sid, &fixed)
        .await;
    assert!(matches!(err, Err(StoreError::Conflict)));
    Ok(())
}
