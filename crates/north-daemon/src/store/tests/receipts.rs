//! Resolve North receipts after a process crash, before lifecycle recovery.
//! This is not a durable protocol journal or a license to submit missing work.
use super::*;

pub(super) fn proposal(key: &str, fingerprint: &str, candidate: &str) -> Check<Submission> {
    Ok(Submission::new(
        Some(SessionId::new("session")?),
        RequestKey::new(key)?,
        Fingerprint::new(fingerprint)?,
        ExecutionId::new(candidate)?,
    ))
}

pub(super) async fn check(db: &impl Store, who: &Owner) -> Check {
    let bound = NonZeroUsize::new(4).ok_or("invalid limit")?;
    let before = db.pending(who, bound).await?;
    assert_eq!(before.len(), 4);
    for key in ["started", "reserved"] {
        // The same key and digest also exist outside the session.
        let unscoped = request(key)?;
        assert_eq!(
            db.receipt(who, &unscoped).await?,
            Some(unscoped.execution().clone())
        );
        let original = ExecutionId::new(format!("execution-{key}"))?;
        let retry = proposal(key, "fp", "replacement")?;
        assert_eq!(db.receipt(who, &retry).await?, Some(original));
        let changed = proposal(key, "changed", "replacement")?;
        assert!(matches!(
            db.receipt(who, &changed).await,
            Err(StoreError::Conflict)
        ));
        for outsider in [
            Owner::new(PrincipalId::new("other")?, who.scope().clone()),
            Owner::new(who.principal().clone(), ScopeId::new("other")?),
        ] {
            assert!(matches!(
                db.receipt(&outsider, &retry).await,
                Err(StoreError::Missing)
            ));
        }
    }
    let missing = proposal("unseen", "fp", "replacement")?;
    assert_eq!(db.receipt(who, &missing).await?, None);
    assert!(matches!(
        db.snapshot(who, missing.execution()).await,
        Err(StoreError::Missing)
    ));
    let after = db.pending(who, bound).await?;
    assert_eq!(after.len(), before.len());
    assert!(before.iter().all(|entry| after.contains(entry)));
    Ok(())
}
