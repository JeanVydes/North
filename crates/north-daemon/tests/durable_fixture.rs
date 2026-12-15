#![cfg(target_os = "linux")]
//! Seed the exact official RAEP reservation that can survive a death before
//! North has an admission receipt. No fake daemon or provider is involved.
use north_runtime::{Fingerprint, Owner, PrincipalId, RequestKey, ScopeId, Store};
use north_store_sql::sqlite_open;
use raep_core::OperationKey;
use raep_ports::{DurableAdmission, DurableSessionJournal, OperationIntent, OperationReservation};
use raep_types::{
    AttachmentId, CapabilitySet, Content, ContentPart, InvocationId, Message, MessageId, Principal,
    Request, ResourceRef, SessionId, SubjectId, SubmitRequest,
};
use std::{env, path::PathBuf, time::SystemTime};

#[tokio::test]
#[ignore = "creates a synthetic pre-admission reservation; run tests/durable_restart.py"]
async fn reserve_without_host_receipt() -> Result<(), Box<dyn std::error::Error>> {
    let database = PathBuf::from(env::var("NORTH_WITNESS_DATABASE")?);
    let checkpoint = PathBuf::from(env::var("NORTH_WITNESS_CHECKPOINT")?);
    sqlite_open::run(database, move |store| async move {
        let owner = Owner::new(PrincipalId::new("ci-owner")?, ScopeId::new("local-ci")?);
        let (store, journal) = store.with_journal(&owner).await?;
        let session = SessionId::generate();
        store
            .create(
                &owner,
                &RequestKey::new("fixture-session")?,
                &Fingerprint::new("fixture-session")?,
                &north_runtime::SessionId::new(session.as_str())?,
            )
            .await?;
        let lease = journal.acquire(session.as_str(), "fixture", 5_000).await?;
        let input = SubmitRequest {
            attachment: AttachmentId::generate(),
            invocation: InvocationId::generate(),
            message: Message {
                id: MessageId::generate(),
                content: Content::new(vec![ContentPart::Text("must not dispatch".into())])?,
            },
        };
        let key = OperationKey::new(
            Principal {
                subject: SubjectId::new("ci-owner")?,
                tenant: None,
            },
            ResourceRef::Session(session.clone()),
            input.invocation.clone(),
        );
        let fingerprint =
            raep_server::idempotency::request_fingerprint(&Request::Submit(input.clone()), &key)
                .map_err(|_| std::io::Error::other("could not fingerprint fixture"))?;
        let reservation = OperationReservation {
            allow_effect: true,
            session: session.clone(),
            key,
            fingerprint,
            now_millis: i64::try_from(
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)?
                    .as_millis(),
            )?,
            retention_millis: 86_400_000,
            intent: OperationIntent::Submission {
                input: Box::new(input.message.clone()),
                negotiated: CapabilitySet::new(),
            },
            retry_with_stable_key: false,
        };
        assert_eq!(
            journal
                .reserve_operation(&reservation, lease.fencing_token)
                .await?,
            DurableAdmission::Fresh
        );
        // Surrender ownership, not the prepared operation. Production opening
        // resumes it under a new fence and may only look up the host receipt.
        journal.release(&lease).await?;
        std::fs::write(checkpoint, serde_json::to_vec(&(session, input))?)?;
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    })
    .await?
    .map_err(|error| -> Box<dyn std::error::Error> { error })?;
    Ok(())
}
