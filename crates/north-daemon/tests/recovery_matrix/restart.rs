//! Restart recovery witness for B3-02 with bounded journal retention.

use std::sync::{Arc, atomic::AtomicUsize};

use north_domain::{
    AttachAccess, AttachRequest, ClientId, ErrorCode, ExecutionId, InvocationId, Message,
    NorthSessionTarget, Request, Response, Sequence, SessionId, SessionTarget, StandardErrorCode,
    StreamId, StreamPosition, SubmitRequest,
};

use super::support::{
    Check, CountingModel, attach_expect, connect_as, drain_to_terminal, send_req, start_durable,
};

async fn submit_and_drain(
    addr: std::net::SocketAddr,
) -> Check<(SessionId, StreamId, ExecutionId, Vec<u64>)> {
    let mut client = connect_as(addr, ClientId::generate(), true).await?;
    let binding = attach_expect(
        &mut client,
        SessionTarget::Create(NorthSessionTarget::Service),
        AttachAccess::AcquireController,
        None,
    )
    .await?;
    let Response::Accepted(acc) = send_req(
        &mut client,
        Request::Submit(SubmitRequest {
            attachment: binding.attachment,
            invocation: InvocationId::generate(),
            message: Message::user("restart-bounded"),
        }),
    )
    .await?
    else {
        return Err("expected accepted".into());
    };
    let delivered = drain_to_terminal(&mut client, &acc.execution, true).await?;
    assert!(
        delivered.len() >= 4,
        "expected >= 4 events, got {delivered:?}"
    );
    client.shutdown().await?;
    Ok((binding.session, binding.stream, acc.execution, delivered))
}

#[tokio::test]
pub(super) async fn daemon_restart_preserves_replay_and_rejects_expired_or_missing_checkpoint()
-> Check {
    let root = tempfile::tempdir()?;
    let store_dir = root.path().join("store");
    let journal_dir = root.path().join("journal");
    std::fs::create_dir_all(&store_dir)?;
    std::fs::create_dir_all(&journal_dir)?;

    let calls1 = Arc::new(AtomicUsize::new(0));
    let d1 = start_durable(
        &store_dir,
        &journal_dir,
        2,
        CountingModel::new(calls1.clone())?,
    )
    .await?;
    let (session, stream, execution, all_seqs) = submit_and_drain(d1.addr).await?;
    assert_eq!(calls1.load(std::sync::atomic::Ordering::SeqCst), 1);
    d1.shutdown().await?;
    // Wait for the previous ProtocolServer instance's 5s durable ownership lease to expire
    // (raep_server generates a fresh random owner UUID per instance and does not release leases
    // on shutdown).
    tokio::time::sleep(std::time::Duration::from_millis(5_200)).await;

    let calls2 = Arc::new(AtomicUsize::new(0));
    let d2 = start_durable(
        &store_dir,
        &journal_dir,
        2,
        CountingModel::new(calls2.clone())?,
    )
    .await?;
    let outcome = async {
        let mut c = connect_as(d2.addr, ClientId::generate(), true).await?;
        let stale = StreamPosition {
            stream: stream.clone(),
            sequence: Sequence::new(1).ok_or("seq")?,
        };
        for (after_label, after) in [("stale", Some(stale)), ("none", None)] {
            let rejected = send_req(
                &mut c,
                Request::Attach(AttachRequest {
                    target: SessionTarget::Existing(session.clone()),
                    access: AttachAccess::Observe,
                    invocation: InvocationId::generate(),
                    after,
                }),
            )
            .await?;
            let Response::Rejected(err) = rejected else {
                return Err(format!("expected ReplayUnavailable, got {rejected:?}").into());
            };
            assert_eq!(
                err.code,
                ErrorCode::Standard(StandardErrorCode::ReplayUnavailable),
                "unexpected error for after={after_label}: {err:?}"
            );
            let gap = err.replay_gap.ok_or("missing replay_gap")?;
            assert_eq!(gap.stream, stream);
            assert!(gap.earliest.is_some_and(|e| e.get() > 1));
            assert!(
                gap.high_water
                    .is_some_and(|h| Some(h.get()) == all_seqs.last().copied())
            );
        }
        let earliest = all_seqs[all_seqs.len() - 2];
        let _ = attach_expect(
            &mut c,
            SessionTarget::Existing(session),
            AttachAccess::Observe,
            Some(StreamPosition {
                stream,
                sequence: Sequence::new(earliest - 1).ok_or("seq")?,
            }),
        )
        .await?;
        let tail = drain_to_terminal(&mut c, &execution, false).await?;
        assert_eq!(tail, all_seqs[all_seqs.len() - 2..].to_vec());
        assert_eq!(calls2.load(std::sync::atomic::Ordering::SeqCst), 0);
        c.shutdown().await?;
        Ok::<_, Box<dyn std::error::Error>>(())
    }
    .await;
    d2.shutdown().await?;
    outcome
}
