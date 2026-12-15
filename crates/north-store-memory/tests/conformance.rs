#![doc = "Public contract and capacity tests for the production volatile adapter."]
use norte_core as scenario_sdk;
use norte_core::StreamEvent;
use north_runtime::{
    Admission, Change, Cursor, ExecutionId, Fingerprint, Observation, Outcome, Owner, PrincipalId,
    RequestKey, Revision, ScopeId, State, Store, StoreError, Submission, recover,
};
use north_store_memory::Memory;
use std::num::NonZeroUsize;

#[path = "../../../tests/storage_contract/mod.rs"]
mod contract;
#[path = "../../../tests/storage_contract/retained_cancel.rs"]
mod retained_cancel;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

#[tokio::test]
async fn public_contract() -> Check {
    contract::assert_store_contract(&Memory::new()).await
}

#[tokio::test]
async fn cancellation_and_retention() -> Check {
    retained_cancel::verify(&Memory::new()).await
}

fn owner() -> Check<Owner> {
    Ok(Owner::new(
        PrincipalId::new("reader")?,
        ScopeId::new("scope")?,
    ))
}

fn request(key: &str, id: &str) -> Check<Submission> {
    Ok(Submission::new(
        None,
        RequestKey::new(key)?,
        Fingerprint::new("exact")?,
        ExecutionId::new(id)?,
    ))
}

#[tokio::test]
async fn payload_limit_keeps_settlement_and_recovery_available() -> Check {
    let store = Memory::new();
    let who = owner()?;
    for key in ["complete", "recover"] {
        let req = request(key, key)?;
        let id = req.execution();
        assert_eq!(store.admit(&who, &req).await?, Admission::Fresh(id.clone()));
        let mut prior = store
            .change(&who, id, Revision::new(0), Change::Start)
            .await?;
        // Fill the byte budget below the per-record cap and below the event cap.
        let payload = "a".repeat(80 * 1024);
        for _ in 0..3 {
            prior = store
                .change(
                    &who,
                    id,
                    prior.revision(),
                    Change::Observe(Box::new(StreamEvent::TextDelta {
                        index: 0,
                        text: payload.clone(),
                    })),
                )
                .await?;
        }
        assert!(matches!(
            store
                .change(
                    &who,
                    id,
                    prior.revision(),
                    Change::Observe(Box::new(StreamEvent::TextDelta {
                        index: 0,
                        text: payload
                    }))
                )
                .await,
            Err(StoreError::Limit)
        ));
        assert_eq!(store.snapshot(&who, id).await?, prior);
        assert_eq!(store.next(&who, id, prior.cursor()).await?, None);
        let (terminal, expected) = if key == "recover" {
            recover(&store, &who, NonZeroUsize::MIN).await?;
            (store.snapshot(&who, id).await?, Outcome::Indeterminate)
        } else {
            (
                store
                    .change(
                        &who,
                        id,
                        prior.revision(),
                        Change::Settle(Outcome::Completed),
                    )
                    .await?,
                Outcome::Completed,
            )
        };
        assert_eq!(terminal.state(), State::Terminal(expected));
        assert_eq!(
            store.next(&who, id, prior.cursor()).await?,
            Some((terminal.cursor(), Observation::Terminal(expected)))
        );
    }
    Ok(())
}

#[tokio::test]
async fn capacity_limits_reject_fresh_requests_but_keep_receipts() -> Check {
    let store = Memory::new();
    let who = owner()?;
    for i in 0..128 {
        let key = i.to_string();
        let req = request(&key, &key)?;
        let id = req.execution();
        assert_eq!(store.admit(&who, &req).await?, Admission::Fresh(id.clone()));
        store
            .change(&who, id, Revision::new(0), Change::Cancel)
            .await?;
    }
    assert!(matches!(
        store.admit(&who, &request("new", "new")?).await,
        Err(StoreError::Limit)
    ));
    assert_eq!(
        store.admit(&who, &request("1", "proposed")?).await?,
        Admission::Replay(ExecutionId::new("1")?)
    );
    assert_eq!(
        store
            .next(&who, &ExecutionId::new("1")?, Cursor::new(0))
            .await?
            .map(|entry| entry.1),
        Some(Observation::Terminal(Outcome::Cancelled))
    );
    Ok(())
}

#[tokio::test]
async fn nested_vendor_usage_survives_with_exact_float_bits() -> Check {
    let store = Memory::new();
    let who = owner()?;
    let request = request("usage", "one")?;
    let id = request.execution();
    assert_eq!(
        store.admit(&who, &request).await?,
        Admission::Fresh(id.clone())
    );
    let active = store
        .change(&who, id, Revision::new(0), Change::Start)
        .await?;
    let usage: norte_core::Usage = serde_json::from_str(
        r#"{"vendor":{"billing":{"line_items":[{"precise":-2.3901089342369645e-241}]}}}"#,
    )?;
    let bits = |usage: &norte_core::Usage| {
        usage
            .vendor
            .get("billing")
            .and_then(|node| node.pointer("/line_items/0/precise"))
            .and_then(|node| node.as_f64().map(f64::to_bits))
    };
    let expected = Some(0x8df9_7fe9_05c3_ae7f_u64);
    assert_eq!(bits(&usage), expected);
    let changed = store
        .change(
            &who,
            id,
            active.revision(),
            Change::Observe(Box::new(StreamEvent::Usage(usage.clone()))),
        )
        .await?;
    assert_eq!(bits(changed.usage()), expected);
    assert_eq!(bits(store.snapshot(&who, id).await?.usage()), expected);
    assert_eq!(
        store.next(&who, id, active.cursor()).await?,
        Some((
            changed.cursor(),
            Observation::Inference(Box::new(StreamEvent::Usage(usage))),
        ))
    );
    Ok(())
}

#[tokio::test]
async fn nested_vendor_usage_exceeding_storage_depth_cannot_mutate_or_block_settlement() -> Check {
    let store = Memory::new();
    let who = owner()?;
    let request = request("depth", "one")?;
    let id = request.execution();
    assert_eq!(
        store.admit(&who, &request).await?,
        Admission::Fresh(id.clone())
    );
    let active = store
        .change(&who, id, Revision::new(0), Change::Start)
        .await?;
    let nested = format!(
        r#"{{"vendor":{{"deep":{}0{}}}}}"#,
        "[".repeat(64),
        "]".repeat(64)
    );
    let usage: norte_core::Usage = serde_json::from_str(&nested)?;
    assert!(matches!(
        store
            .change(
                &who,
                id,
                active.revision(),
                Change::Observe(Box::new(StreamEvent::Usage(usage)))
            )
            .await,
        Err(StoreError::Limit)
    ));
    assert_eq!(store.snapshot(&who, id).await?, active);
    assert_eq!(store.next(&who, id, active.cursor()).await?, None);
    let completed = store
        .change(
            &who,
            id,
            active.revision(),
            Change::Settle(Outcome::Completed),
        )
        .await?;
    assert_eq!(completed.state(), State::Terminal(Outcome::Completed));
    Ok(())
}

#[tokio::test]
async fn an_unpolled_admission_has_no_effect() -> Check {
    let store = Memory::new();
    let who = owner()?;
    let submission = request("unpolled", "unpolled")?;
    let pending = store.admit(&who, &submission);
    assert_eq!(store.receipt(&who, &submission).await?, None);
    drop(pending);
    assert!(matches!(
        store.snapshot(&who, submission.execution()).await,
        Err(StoreError::Missing)
    ));
    assert_eq!(
        store.admit(&who, &submission).await?,
        Admission::Fresh(submission.execution().clone())
    );
    Ok(())
}
