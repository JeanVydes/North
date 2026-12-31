//! Multi-principal deduplication and host-pinned blob retention tests for [`ArtifactStore`].

use super::ArtifactStore;
use norte::{BlobId, BlobStore, MediaKind, MediaPart, MediaSource, Message, MimeType, Part, Role};
use north_domain::ArtifactId;
use raep_types::{Principal, SessionId, SubjectId};

fn principal(name: &str) -> Principal {
    Principal {
        subject: SubjectId::new(name).expect("valid subject"),
        tenant: None,
    }
}

fn blob_message(id: BlobId) -> Message {
    Message::new(
        Role::User,
        vec![Part::Media(MediaPart::new(
            MediaKind::Document,
            MediaSource::Blob(id),
            MimeType::new("application/pdf").expect("mime"),
        ))],
    )
}

#[tokio::test]
async fn two_principals_same_bytes_and_host_pin_stay_isolated() {
    let store = ArtifactStore::default();
    let alice = principal("alice");
    let bob = principal("bob");
    let s_alice = SessionId::new("sess-alice").expect("s");
    let s_bob = SessionId::new("sess-bob").expect("s");
    let payload = b"%PDF-1.7\nshared-bytes\n%%EOF\n".to_vec();
    let blob_id = BlobId::of(&payload);
    let artifact_res = ArtifactId::new(blob_id).to_resource_id().expect("res");
    let len = u64::try_from(payload.len()).expect("len");

    // Alice uploads, then Bob uploads identical bytes.
    let st_a = store
        .begin(&alice, &s_alice, &payload)
        .expect("alice begin");
    let res_a = store.finish(&alice, &st_a, len).expect("alice finish");
    let st_b = store.begin(&bob, &s_bob, &payload).expect("bob begin");
    let res_b = store.finish(&bob, &st_b, len).expect("bob finish");
    assert_eq!(res_a, artifact_res);
    assert_eq!(res_b, artifact_res);
    assert!(store.belongs_to(&alice, &s_alice, &artifact_res));
    assert!(store.belongs_to(&bob, &s_bob, &artifact_res));

    // Releasing Alice's session must NOT evict Bob's ownership or bytes.
    store.release_session(&alice, &s_alice);
    assert!(!store.belongs_to(&alice, &s_alice, &artifact_res));
    assert!(store.belongs_to(&bob, &s_bob, &artifact_res));
    let mut msg = blob_message(blob_id);
    store
        .resolve_message_blobs(&bob, &s_bob, &mut msg)
        .expect("bob still resolves");
    assert!(
        store
            .resolve_message_blobs(&alice, &s_alice, &mut blob_message(blob_id))
            .is_err()
    );

    // Pinning via BlobStore::put survives releasing Bob's session too,
    // without granting Bob session ownership after release.
    let pinned = store.put(&payload).await.expect("host put");
    assert_eq!(pinned, blob_id);
    store.release_session(&bob, &s_bob);
    assert!(store.contains(blob_id).await.expect("contains"));
    assert_eq!(store.get(blob_id).await.expect("get"), payload);
    assert!(!store.belongs_to(&bob, &s_bob, &artifact_res));
    assert!(
        store
            .resolve_message_blobs(&bob, &s_bob, &mut blob_message(blob_id))
            .is_err()
    );
}

#[tokio::test]
async fn artifact_access_enforces_principal_and_session_ownership() {
    use north_operation_api::ArtifactAccess;
    let store = ArtifactStore::default();
    let alice = principal("alice");
    let bob = principal("bob");
    let s1 = SessionId::new("sess-1").expect("s1");
    let s2 = SessionId::new("sess-2").expect("s2");
    let payload = b"\x89PNG\r\n\x1a\nowned-image".to_vec();
    let artifact = ArtifactId::new(BlobId::of(&payload));
    let len = u64::try_from(payload.len()).expect("len");
    let st = store.begin(&alice, &s1, &payload).expect("begin");
    let _ = store.finish(&alice, &st, len).expect("finish");

    assert_eq!(
        store
            .read_session_artifact(&alice, &s1, artifact)
            .await
            .expect("owner read"),
        Some(payload)
    );
    assert_eq!(
        store
            .read_session_artifact(&alice, &s2, artifact)
            .await
            .expect("wrong session"),
        None
    );
    assert_eq!(
        store
            .read_session_artifact(&bob, &s1, artifact)
            .await
            .expect("wrong principal"),
        None
    );
    store.release_session(&alice, &s1);
    assert_eq!(
        store
            .read_session_artifact(&alice, &s1, artifact)
            .await
            .expect("released session"),
        None
    );
}
