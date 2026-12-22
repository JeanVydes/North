use super::{
    Change, ExecutionId, Fingerprint, Owner, PrincipalId, RequestKey, Revision, ScopeId, State,
    StoreError, Submission, Test, admission, database, observe, records,
};

#[tokio::test]
async fn nested_usage_limits_do_not_change_revision_or_prevent_settlement() -> Test {
    let (_directory, db) = database(false).await?;
    let owner = Owner::new(PrincipalId::new("alice")?, ScopeId::new("test")?);
    let request = Submission::new(
        None,
        RequestKey::new("nested")?,
        Fingerprint::new("exact")?,
        ExecutionId::new("nested")?,
    );
    let id = request.execution();
    let _ = admission::admit(&db, None, &owner, &request).await?;
    let active = records::change(&db, None, &owner, id, Revision::new(0), Change::Start).await?;
    let nested = format!(
        r#"{{"vendor":{{"deep":{}0{}}}}}"#,
        "[".repeat(64),
        "]".repeat(64)
    );
    let usage: norte_core::Usage = serde_json::from_str(&nested)?;
    let event = Change::Observe(Box::new(norte_core::StreamEvent::Usage(usage)));
    assert!(matches!(
        records::change(&db, None, &owner, id, active.revision(), event).await,
        Err(StoreError::Limit)
    ));
    assert_eq!(records::snapshot(&db, &owner, id).await?, active);
    assert_eq!(observe::next(&db, &owner, id, active.cursor()).await?, None);
    let outcome = north_runtime::Outcome::Completed;
    let settled = records::change(
        &db,
        None,
        &owner,
        id,
        active.revision(),
        Change::Settle(outcome),
    )
    .await?;
    assert_eq!(settled.state(), State::Terminal(outcome));
    Ok(())
}
