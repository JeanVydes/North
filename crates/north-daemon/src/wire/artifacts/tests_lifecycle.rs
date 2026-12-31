//! Per-session bounds, individual release, dedup accounting, and auth isolation tests.

use super::{ArtifactLimits, ArtifactStore};
use norte::{BlobId, BlobStore};
use north_domain::ArtifactId;
use raep_types::{Principal, SessionId, SubjectId};
use std::collections::BTreeMap;

fn principal(name: &str) -> Principal {
    Principal {
        subject: SubjectId::new(name).expect("subject"),
        tenant: None,
    }
}

fn session(name: &str) -> SessionId {
    SessionId::new(name).expect("session")
}

fn assert_invariants(store: &ArtifactStore) {
    let tables = store.guard();
    let staging_bytes: usize = tables.staging.values().map(|s| s.bytes.len()).sum();
    let blob_bytes: usize = tables.blobs.values().map(|b| b.bytes.len()).sum();
    assert_eq!(tables.total_bytes, staging_bytes.saturating_add(blob_bytes));

    let mut expected: BTreeMap<(Principal, SessionId), (usize, usize, usize)> = BTreeMap::new();
    for s in tables.staging.values() {
        let entry = expected
            .entry((s.principal.clone(), s.session.clone()))
            .or_default();
        entry.0 = entry.0.saturating_add(s.bytes.len());
        entry.2 = entry.2.saturating_add(1);
    }
    for b in tables.blobs.values() {
        for (p, sessions) in &b.owners {
            for s in sessions {
                let entry = expected.entry((p.clone(), s.clone())).or_default();
                entry.0 = entry.0.saturating_add(b.bytes.len());
                entry.1 = entry.1.saturating_add(1);
            }
        }
    }
    assert_eq!(tables.sessions.len(), expected.len());
    for (scope, (bytes, blobs, in_flight)) in expected {
        let actual = tables.sessions.get(&scope).copied().unwrap_or_default();
        assert_eq!(
            (actual.bytes, actual.blobs, actual.in_flight),
            (bytes, blobs, in_flight),
            "accounting mismatch for {scope:?}"
        );
    }
}

#[tokio::test]
async fn individual_release_respects_dedup_host_pin_and_ownership() {
    let store = ArtifactStore::default();
    let alice = principal("alice");
    let bob = principal("bob");
    let s1 = session("s1");
    let s2 = session("s2");
    let s3 = session("s3");
    let data = b"%PDF-1.7\nshared-lifecycle\n%%EOF\n".to_vec();
    let blob_id = BlobId::of(&data);
    let len = u64::try_from(data.len()).expect("len");

    let u1 = store.begin(&alice, &s1, &data).expect("u1");
    let _ = store.finish(&alice, &u1, len).expect("f1");
    let u2 = store.begin(&alice, &s2, &data).expect("u2");
    let _ = store.finish(&alice, &u2, len).expect("f2");
    let u3 = store.begin(&bob, &s3, &data).expect("u3");
    let _ = store.finish(&bob, &u3, len).expect("f3");
    // Uploading the same bytes again inside the same session is idempotent.
    let u1_dup = store.begin(&alice, &s1, &data).expect("u1 dup");
    let _ = store.finish(&alice, &u1_dup, len).expect("f1 dup");
    assert_invariants(&store);

    // Wrong principal/session release handle is rejected by belongs_to.
    let rel_s2 = ArtifactId::new(blob_id)
        .to_release_resource_id(&s2)
        .expect("rel");
    assert!(!store.belongs_to(&alice, &s1, &rel_s2));
    assert!(!store.belongs_to(&bob, &s3, &rel_s2));
    assert!(store.belongs_to(&alice, &s2, &rel_s2));

    // Releasing (alice, s1) leaves (alice, s2) and (bob, s3) intact.
    assert!(store.release_blob(&alice, &s1, blob_id));
    assert!(!store.release_blob(&alice, &s1, blob_id));
    assert_invariants(&store);
    assert!(store.belongs_to(&alice, &s2, &rel_s2));
    assert!(store.contains(blob_id).await.expect("contains"));

    // Pinning via BlobStore::put keeps bytes alive after all sessions release.
    let _ = store.put(&data).await.expect("pin");
    assert!(store.release_blob(&alice, &s2, blob_id));
    assert!(store.release_blob(&bob, &s3, blob_id));
    assert_invariants(&store);
    assert!(store.contains(blob_id).await.expect("still pinned"));
    assert_eq!(store.get(blob_id).await.expect("get"), data);
}

#[test]
fn per_session_limits_isolate_noisy_session_from_other_sessions() {
    let store = ArtifactStore::new(ArtifactLimits {
        artifact_bytes: 1024,
        total_bytes: 4096,
        in_flight: 8,
        blobs: 16,
        session_bytes: 100,
        session_blobs: 2,
        session_in_flight: 1,
    });
    let alice = principal("alice");
    let s1 = session("noisy");
    let s2 = session("healthy");

    // In-flight limit blocks second concurrent upload on `s1`, not `s2`.
    let x1 = store.begin(&alice, &s1, &[1u8; 40]).expect("x1");
    assert!(store.begin(&alice, &s1, &[2u8; 10]).is_err());
    let x2 = store.begin(&alice, &s2, &[3u8; 40]).expect("x2");
    assert_invariants(&store);

    let _ = store.finish(&alice, &x1, 40).expect("finish x1");
    assert_invariants(&store);

    // Byte limit blocks oversized second blob on `s1`, not `s2`.
    assert!(store.begin(&alice, &s1, &[4u8; 70]).is_err());
    let x3 = store.begin(&alice, &s1, &[4u8; 40]).expect("x3");
    let _ = store.finish(&alice, &x3, 40).expect("finish x3");
    assert_invariants(&store);

    // Blob count limit blocks third blob on `s1` even when bytes remain.
    let x4 = store.begin(&alice, &s1, &[5u8; 10]).expect("x4");
    assert!(store.finish(&alice, &x4, 10).is_err());
    assert_invariants(&store);

    // Releasing one blob on `s1` restores capacity cleanly; `s2` stays intact.
    assert!(store.release_blob(&alice, &s1, BlobId::of(&[1u8; 40])));
    let x5 = store.begin(&alice, &s1, &[5u8; 10]).expect("x5");
    let _ = store.finish(&alice, &x5, 10).expect("finish x5");
    assert_invariants(&store);

    let _ = store.finish(&alice, &x2, 40).expect("finish x2");
    store.release_session(&alice, &s1);
    assert_invariants(&store);
    assert!(store.belongs_to(
        &alice,
        &s2,
        &ArtifactId::of(&[3u8; 40]).to_resource_id().expect("r")
    ));
}
