//! Host commit preceded ownership loss, but RAEP never published acceptance.
use super::*;

#[test]
fn new_fence_recovers_committed_identity_before_raep_acceptance() -> Check {
    let mut f = trial()?;
    assert!(matches!(f.start()?, Continue(Admission::Fresh(id)) if &id == f.job.execution()));
    f.check("consumed", 1)?;
    f.inject("UPDATE clock SET millis=10")?;
    let next = f
        .journal
        .acquire(f.request.session.as_str(), "second", 10)?;
    assert!(next.fencing_token > f.token);
    let out = accepted("first")?;
    assert!(f.settle(&out).is_err());
    f.token = next.fencing_token;
    f.recover()?;

    let mut conflict = f.request.clone();
    conflict.fingerprint = raep_core::Fingerprint::new([1; 32]);
    assert_eq!(
        f.journal.reserve_operation(&conflict, f.token)?,
        raep_ports::DurableAdmission::Conflict
    );
    let changed = InvocationContext::new(conflict.key, conflict.fingerprint, CapabilitySet::new());
    let (key, fp) = crate::wire::identity(&changed, &BINDING)?;
    let candidate = Submission::new(
        f.job.session().cloned(),
        key,
        fp,
        ExecutionId::new("other")?,
    );
    assert!(admit(&f.db, &f.owner, &candidate, &changed, &BINDING).is_err());
    assert!(matches!(f.start()?, Continue(Admission::Replay(id)) if &id == f.job.execution()));
    assert!(f.settle(&accepted("other")?).is_err());
    f.settle(&out)?;
    assert!(f.settle(&out).is_err());
    assert_eq!(
        f.journal.reserve_operation(&f.request, f.token)?,
        Replayed {
            outcome: Box::new(out)
        }
    );
    f.check("consumed", 1)
}
