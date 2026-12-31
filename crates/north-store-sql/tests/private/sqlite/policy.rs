//! `SQLite` round-trip and conflict tests for persisted session agent policies.

use super::{
    Fingerprint, Owner, PrincipalId, RequestKey, ScopeId, SessionId, StoreError, Test, database,
    session,
};
use north_runtime::SessionAgentBinding;
use std::collections::BTreeSet;

#[tokio::test]
async fn sqlite_persists_fixed_and_workspace_agent_policies_and_rejects_conflicts() -> Test {
    let (_directory, db) = database(false).await?;
    let owner = Owner::new(PrincipalId::new("alice")?, ScopeId::new("workspace")?);
    let fp = Fingerprint::new("policy-fp")?;

    let fixed_sid = SessionId::new("fixed-session")?;
    let fixed = SessionAgentBinding::Fixed("build".to_owned());
    let fixed_key = RequestKey::new("k-fixed")?;
    assert_eq!(
        session::create(&db, None, &owner, &fixed_key, &fp, &fixed_sid, Some(&fixed)).await?,
        fixed_sid
    );
    assert_eq!(
        session::session_agent_policy(&db, &owner, &fixed_sid).await?,
        Some(fixed.clone())
    );
    assert!(matches!(
        session::create(
            &db,
            None,
            &owner,
            &fixed_key,
            &fp,
            &fixed_sid,
            Some(&SessionAgentBinding::WorkspaceAllAuthorized)
        )
        .await,
        Err(StoreError::Conflict)
    ));

    let allow_sid = SessionId::new("ws-allow")?;
    let allowed: BTreeSet<String> = ["build".to_owned(), "plan".to_owned()]
        .into_iter()
        .collect();
    let allow = SessionAgentBinding::WorkspaceAllowList(allowed);
    assert_eq!(
        session::create(
            &db,
            None,
            &owner,
            &RequestKey::new("k-allow")?,
            &fp,
            &allow_sid,
            Some(&allow)
        )
        .await?,
        allow_sid
    );
    assert_eq!(
        session::session_agent_policy(&db, &owner, &allow_sid).await?,
        Some(allow)
    );

    let all_sid = SessionId::new("ws-all")?;
    let all = SessionAgentBinding::WorkspaceAllAuthorized;
    assert_eq!(
        session::create(
            &db,
            None,
            &owner,
            &RequestKey::new("k-all")?,
            &fp,
            &all_sid,
            Some(&all)
        )
        .await?,
        all_sid
    );
    assert_eq!(
        session::session_agent_policy(&db, &owner, &all_sid).await?,
        Some(all)
    );

    db.close().await?;
    Ok(())
}
