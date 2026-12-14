//! Case and normalization are not storage-level identity equivalences.
use north_runtime::{Admission, Fingerprint, Owner, PrincipalId, RequestKey, SessionId, Store};

use super::{Check, assert_hidden, owner, request};

pub(super) async fn assert_exact_identity<S: Store>(store: &S) -> Check {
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
            assert_eq!(store.create(&who, &key, &fp, name).await?, *name);
        }
        let scoped = request(Some(session.clone()), left, "exact", left)?;
        let unscoped = request(None, left, "exact", right)?;
        let other_key = request(None, right, "exact", "different-request")?;
        for req in [&scoped, &unscoped, &other_key] {
            assert_eq!(store.receipt(&who, req).await?, None);
            assert_eq!(
                store.admit(&who, req).await?,
                Admission::Fresh(req.execution().clone())
            );
        }
        for req in [&scoped, &unscoped, &other_key] {
            assert_eq!(
                store.receipt(&who, req).await?,
                Some(req.execution().clone())
            );
        }
        assert!(
            store
                .belongs_to_session(&who, scoped.execution(), &session)
                .await?
        );
        assert!(
            !store
                .belongs_to_session(&who, scoped.execution(), &other_session)
                .await?
        );
        assert!(
            !store
                .belongs_to_session(&who, unscoped.execution(), &session)
                .await?
        );
        for outsider in [&other_scope, &other_principal] {
            assert_hidden(store, outsider, &session, &scoped).await?;
            assert_eq!(store.receipt(outsider, &unscoped).await?, None);
        }
    }
    Ok(())
}
