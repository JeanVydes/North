//! Regression tests for session creation generation floors (104-01) and
//! closed-session floor monotonicity (104-02).

use north_runtime::{
    AdmissionGeneration, Fingerprint, RequestKey, SessionAgentBinding, SessionId, Store, StoreError,
};
use north_store_memory::Memory;

use super::{Check, owner, run_to_terminal, sub};

#[tokio::test]
async fn session_created_in_later_generation_rejects_earlier_submissions_and_lower_retire() -> Check
{
    let store = Memory::new();
    let who = owner("frontier-104-01")?;
    let gen5 = AdmissionGeneration::new(5);

    let plain_sid = SessionId::new("plain-gen5")?;
    store
        .create_in_generation(
            &who,
            &RequestKey::new("plain-gen5-k")?,
            &Fingerprint::new("sess")?,
            &plain_sid,
            gen5,
        )
        .await?;

    let agent_sid = SessionId::new("agent-gen5")?;
    let policy = SessionAgentBinding::Fixed("agent-alpha".to_owned());
    store
        .create_with_policy_in_generation(
            &who,
            &RequestKey::new("agent-gen5-k")?,
            &Fingerprint::new("sess")?,
            &agent_sid,
            &policy,
            gen5,
        )
        .await?;

    for sid in [&plain_sid, &agent_sid] {
        for prior in 0..5_u64 {
            let stale_gen = AdmissionGeneration::new(prior);
            let req = sub(
                Some(sid.clone()),
                &format!("stale-{prior}"),
                &format!("stale-{prior}"),
                stale_gen,
            )?;
            assert!(matches!(
                store.receipt(&who, &req).await,
                Err(StoreError::Retired)
            ));
            assert!(matches!(
                store.admit(&who, &req).await,
                Err(StoreError::Retired)
            ));
            assert!(matches!(
                store.retire_session_generation(&who, sid, stale_gen).await,
                Err(StoreError::Conflict)
            ));
        }

        let current = sub(Some(sid.clone()), "at-gen5", "at-gen5", gen5)?;
        run_to_terminal(&store, &who, &current).await?;
        assert_eq!(store.retire_session_generation(&who, sid, gen5).await?, 0);
        let gen6 = gen5.next().ok_or("overflow")?;
        assert_eq!(store.retire_session_generation(&who, sid, gen6).await?, 1);
    }

    Ok(())
}

#[tokio::test]
async fn retire_closed_sessions_rejects_regression_below_closed_session_floor() -> Check {
    let store = Memory::new();
    let who = owner("frontier-104-02")?;
    let initial = AdmissionGeneration::INITIAL;
    let five = AdmissionGeneration::new(5);
    let nine = AdmissionGeneration::new(9);
    let ten = AdmissionGeneration::new(10);

    let sid = SessionId::new("closed-high-floor")?;
    let key = RequestKey::new("closed-high-floor-k")?;
    let fp = Fingerprint::new("sess")?;
    store
        .create_in_generation(&who, &key, &fp, &sid, initial)
        .await?;
    assert_eq!(store.retire_session_generation(&who, &sid, ten).await?, 0);
    store.close(&who, &sid).await?;

    // Must fail closed without removing the session or setting closed_floor = 5.
    assert!(matches!(
        store.retire_closed_sessions(&who, five).await,
        Err(StoreError::Conflict)
    ));
    // Session is still retained in closed state, so re-creating with its key conflicts.
    assert!(matches!(
        store
            .create_in_generation(&who, &key, &fp, &SessionId::new("other-id")?, five)
            .await,
        Err(StoreError::Conflict)
    ));

    // Retiring at the session's actual floor succeeds and raises closed_floor to 10.
    assert_eq!(store.retire_closed_sessions(&who, ten).await?, 1);
    assert!(matches!(
        store
            .create_in_generation(
                &who,
                &RequestKey::new("new-k-5")?,
                &fp,
                &SessionId::new("new-s-5")?,
                five,
            )
            .await,
        Err(StoreError::Retired)
    ));
    assert!(matches!(
        store
            .create_in_generation(
                &who,
                &RequestKey::new("new-k-9")?,
                &fp,
                &SessionId::new("new-s-9")?,
                nine,
            )
            .await,
        Err(StoreError::Retired)
    ));
    let replacement = SessionId::new("new-s-10")?;
    assert_eq!(
        store
            .create_in_generation(&who, &RequestKey::new("new-k-10")?, &fp, &replacement, ten)
            .await?,
        replacement
    );

    Ok(())
}
