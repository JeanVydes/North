//! B3-02 deterministic recovery matrix: no checkpoint, gap, unconfirmed drop, and restart.
#![cfg(target_os = "linux")]

#[path = "recovery_matrix/restart.rs"]
mod restart;
#[path = "recovery_matrix/support.rs"]
mod support;

use std::sync::{Arc, atomic::AtomicUsize};

use north_domain::{
    AttachAccess, AttachRequest, ClientId, ErrorCode, InvocationId, Message, NorthSessionTarget,
    Request, Response, Sequence, SessionTarget, StandardErrorCode, StreamPosition, SubmitRequest,
};
use support::{
    Check, CountingModel, attach_expect, connect_as, drain_to_terminal, next_event, send_req,
    start_durable, start_volatile,
};

#[tokio::test]
async fn same_client_fresh_client_and_unconfirmed_drop_redeliver_without_readmission() -> Check {
    let root = tempfile::tempdir()?;
    let store_dir = root.path().join("store");
    let journal_dir = root.path().join("journal");
    std::fs::create_dir_all(&store_dir)?;
    std::fs::create_dir_all(&journal_dir)?;

    let calls = Arc::new(AtomicUsize::new(0));
    let daemon = start_durable(
        &store_dir,
        &journal_dir,
        64,
        CountingModel::new(calls.clone())?,
    )
    .await?;
    let outcome = async {
        let cid1 = ClientId::generate();
        let mut c1 = connect_as(daemon.addr, cid1.clone(), true).await?;
        let binding = attach_expect(
            &mut c1,
            SessionTarget::Create(NorthSessionTarget::Service),
            AttachAccess::AcquireController,
            None,
        )
        .await?;
        let inv = InvocationId::generate();
        let Response::Accepted(acc) = send_req(
            &mut c1,
            Request::Submit(SubmitRequest {
                attachment: binding.attachment.clone(),
                invocation: inv.clone(),
                message: Message::user("recover-me"),
            }),
        )
        .await?
        else {
            return Err("expected accepted".into());
        };
        // Confirm seq 1 (and flush ACK to server), receive seq 2 mid-delivery, then drop.
        let (first_seq, p1, _) = next_event(&mut c1).await?;
        assert_eq!(first_seq, 1);
        c1.confirm_processed(&p1)?;
        assert!(c1.acknowledge_confirmed(0).await?.is_some());
        let (second_seq, _unconfirmed, _) = next_event(&mut c1).await?;
        assert_eq!(second_seq, 2);
        drop(c1);

        // Same client reconnects after seq 1: seq 2 must be redelivered (not implicitly ACKed).
        let cursor1 = StreamPosition {
            stream: binding.stream.clone(),
            sequence: Sequence::new(1).ok_or("seq")?,
        };
        let mut c1b = connect_as(daemon.addr, cid1, true).await?;
        let b1b = attach_expect(
            &mut c1b,
            SessionTarget::Existing(binding.session.clone()),
            AttachAccess::AcquireController,
            Some(cursor1.clone()),
        )
        .await?;
        let replayed = drain_to_terminal(&mut c1b, &acc.execution, true).await?;
        assert_eq!(replayed.first().copied(), Some(2));

        // Lost-response retry with same invocation returns original acceptance, no re-execution.
        let Response::Accepted(replay_acc) = send_req(
            &mut c1b,
            Request::Submit(SubmitRequest {
                attachment: b1b.attachment,
                invocation: inv,
                message: Message::user("recover-me"),
            }),
        )
        .await?
        else {
            return Err("expected idempotent acceptance".into());
        };
        assert_eq!(replay_acc.execution, acc.execution);
        c1b.shutdown().await?;

        // Fresh client reattaches from seq 1 and replays from seq 2 through terminal.
        let mut c2 = connect_as(daemon.addr, ClientId::generate(), true).await?;
        let _ = attach_expect(
            &mut c2,
            SessionTarget::Existing(binding.session),
            AttachAccess::Observe,
            Some(cursor1),
        )
        .await?;
        let fresh_seqs = drain_to_terminal(&mut c2, &acc.execution, false).await?;
        assert_eq!(fresh_seqs, replayed);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        c2.shutdown().await?;
        Ok::<_, Box<dyn std::error::Error>>(())
    }
    .await;
    daemon.shutdown().await?;
    outcome
}

async fn submit_keeping_early_events(
    client: &mut raep_client::Client<
        north_domain::NorthDomain,
        raep_net::NetworkCarrier<north_domain::NorthDomain>,
    >,
    request: Request,
) -> Result<
    (
        north_domain::ExecutionAccepted,
        Vec<(u64, raep_client::Processed<north_domain::NorthDomain>)>,
    ),
    Box<dyn std::error::Error>,
> {
    let id = client
        .send(north_domain::Envelope::new(
            north_domain::FrameId::generate(),
            0,
            (),
            request,
        ))
        .await?;
    let mut early = Vec::new();
    let acc = loop {
        let item = client.receive().await?.ok_or("eof before accepted")?;
        match item.frame.clone() {
            north_domain::Frame::Response(resp) => {
                assert_eq!(resp.header.metadata.request, id);
                let Response::Accepted(accepted) = resp.message else {
                    return Err("expected accepted".into());
                };
                break accepted;
            }
            north_domain::Frame::Event(_) => {
                if let raep_client::Delivery::Deliver { sequence } = item.delivery {
                    early.push((sequence, item));
                }
            }
            _ => {}
        }
    };
    Ok((acc, early))
}

#[tokio::test]
async fn fresh_client_without_checkpoint_replays_or_reports_explicit_gap() -> Check {
    // Subcase A: unreclaimed stream replays from sequence 1 with after: None.
    let calls = Arc::new(AtomicUsize::new(0));
    let daemon = start_volatile(CountingModel::new(calls.clone())?).await?;
    let outcome = async {
        let mut c1 = connect_as(daemon.addr, ClientId::generate(), false).await?;
        let b1 = attach_expect(
            &mut c1,
            SessionTarget::Create(NorthSessionTarget::Service),
            AttachAccess::AcquireController,
            None,
        )
        .await?;
        let (acc, early) = submit_keeping_early_events(
            &mut c1,
            Request::Submit(SubmitRequest {
                attachment: b1.attachment.clone(),
                invocation: InvocationId::generate(),
                message: Message::user("no-checkpoint"),
            }),
        )
        .await?;
        let mut fresh_unreclaimed = connect_as(daemon.addr, ClientId::generate(), false).await?;
        let _ = attach_expect(
            &mut fresh_unreclaimed,
            SessionTarget::Existing(b1.session.clone()),
            AttachAccess::Observe,
            None,
        )
        .await?;
        let delivered = drain_to_terminal(&mut fresh_unreclaimed, &acc.execution, false).await?;
        assert_eq!(delivered.first().copied(), Some(1));
        fresh_unreclaimed.shutdown().await?;

        // Subcase B: confirm seq 1, flush ACK, and detach so seq 1 is reclaimed; after: None reports gap.
        let (first_seq, p1) = if let Some(first) = early.into_iter().next() {
            first
        } else {
            let (seq, item, _) = next_event(&mut c1).await?;
            (seq, item)
        };
        assert_eq!(first_seq, 1);
        c1.confirm_processed(&p1)?;
        assert!(c1.acknowledge_confirmed(0).await?.is_some());
        let _ = drain_to_terminal(&mut c1, &acc.execution, false).await?;
        let _ = send_req(
            &mut c1,
            Request::Detach(north_domain::DetachRequest {
                attachment: b1.attachment,
            }),
        )
        .await?;
        c1.shutdown().await?;

        let mut fresh = connect_as(daemon.addr, ClientId::generate(), false).await?;
        let rejected = send_req(
            &mut fresh,
            Request::Attach(AttachRequest {
                target: SessionTarget::Existing(b1.session.clone()),
                access: AttachAccess::Observe,
                invocation: InvocationId::generate(),
                after: None,
            }),
        )
        .await?;
        let Response::Rejected(err) = rejected else {
            return Err(format!("expected ReplayUnavailable, got {rejected:?}").into());
        };
        assert_eq!(
            err.code,
            ErrorCode::Standard(StandardErrorCode::ReplayUnavailable)
        );
        let gap = err.replay_gap.ok_or("missing replay_gap")?;
        assert_eq!(gap.stream, b1.stream);
        assert!(gap.earliest.is_none_or(|e| e.get() > 1));
        assert!(fresh.attachment().is_none());

        // Explicit attach at reported high_water succeeds without fabricating skipped events.
        let hw = gap.high_water.ok_or("missing high_water")?;
        let _ = attach_expect(
            &mut fresh,
            SessionTarget::Existing(b1.session),
            AttachAccess::Observe,
            Some(StreamPosition {
                stream: gap.stream,
                sequence: hw,
            }),
        )
        .await?;
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        fresh.shutdown().await?;
        Ok::<_, Box<dyn std::error::Error>>(())
    }
    .await;
    daemon.shutdown().await?;
    outcome
}
