//! Integration tests for atomic, replay-safe session/agent binding in `Memory`.
use north_runtime::{
    Fingerprint, Owner, PrincipalId, RequestKey, ScopeId, SessionId, Store, StoreError,
};
use north_store_memory::Memory;

#[tokio::test]
async fn create_with_agent_is_atomic_and_replay_safe() {
    let store = Memory::new();
    let owner = Owner::new(
        PrincipalId::new("p").expect("p"),
        ScopeId::new("s").expect("s"),
    );
    let key = RequestKey::new("k").expect("key");
    let fp = Fingerprint::new("fp").expect("fp");
    let sid = SessionId::new("s1").expect("sid");
    let got = store
        .create_with_agent(&owner, &key, &fp, &sid, "build")
        .await
        .expect("create");
    assert_eq!(got, sid);
    let again = store
        .create_with_agent(&owner, &key, &fp, &sid, "build")
        .await
        .expect("replay");
    assert_eq!(again, sid);
    let err = store
        .create_with_agent(&owner, &key, &fp, &sid, "other")
        .await
        .expect_err("conflict");
    assert!(matches!(err, StoreError::Conflict));
    let agent = store.session_agent(&owner, &sid).await.expect("lookup");
    assert_eq!(agent.as_deref(), Some("build"));
}

#[tokio::test]
async fn create_with_agent_rejects_partial_replay_without_agent() {
    let store = Memory::new();
    let owner = Owner::new(
        PrincipalId::new("p").expect("p"),
        ScopeId::new("s").expect("s"),
    );
    let key = RequestKey::new("k").expect("key");
    let fp = Fingerprint::new("fp").expect("fp");
    let sid = SessionId::new("s1").expect("sid");
    store.create(&owner, &key, &fp, &sid).await.expect("plain");
    let err = store
        .create_with_agent(&owner, &key, &fp, &sid, "build")
        .await
        .expect_err("must not upgrade plain session");
    assert!(matches!(err, StoreError::Conflict));
}
