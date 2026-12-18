//! Same RAEP session, two bindings selected per execution. Proves host-side
//! selection on one session through the real RAEP client and real daemon.
#![cfg(all(target_os = "linux", feature = "stock-sqlite"))]
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines,
    clippy::disallowed_types,
    reason = "integration test harness"
)]

#[path = "../startup/mod.rs"]
mod startup;
#[path = "support.rs"]
mod support;

use raep_net::Endpoint;
use raep_types::{
    AttachAccess, AttachRequest, ExecutionOutcome, InvocationId, Request, Response, SessionTarget,
};
use std::{net::SocketAddr, process::Command, sync::atomic::Ordering};
use support::*;
mod helpers;
use helpers::*;

#[tokio::test]
async fn one_session_two_bindings_and_unknown_rejected_before_provider() -> R {
    let (provider_addr, calls, models) = mock_provider().await?;
    let (_tmp, dir) = private_dir()?;
    let (reg, digest) = locked_registry()?;
    let config = write_config(&dir, &reg, &digest, provider_addr)?;
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_northd"));
    cmd.arg("--config")
        .arg(&config)
        .env("OPENAI_API_KEY", "test-key")
        .env(
            "NORTH_DAEMON_TOKEN",
            "north-fixture-only-control-secret-00001",
        );
    let (mut daemon, first) = startup::launch(&mut cmd)?;
    let line = first.lines().next().ok_or("no endpoint")?.to_string();
    let addr = line
        .split("http://")
        .nth(1)
        .ok_or_else(|| format!("no addr in '{line}'"))?
        .trim();
    let endpoint: SocketAddr = addr
        .parse()
        .map_err(|e| format!("endpoint parse '{addr}': {e}"))?;
    let endpoint = Endpoint::new(
        &format!("http://{endpoint}/"),
        "north-fixture-only-control-secret-00001",
    )?;

    let mut client = connect(&endpoint).await?;
    let Response::Discovery(catalog) = exchange(
        &mut client,
        Request::Discover(raep_types::DiscoverRequest {}),
    )
    .await?
    else {
        return Err("no discovery".into());
    };
    let [agent] = catalog.agents.as_slice() else {
        return Err("expected one agent".into());
    };
    let attachment = match exchange(
        &mut client,
        Request::Attach(AttachRequest {
            target: SessionTarget::Create(agent.id.clone()),
            access: AttachAccess::AcquireController,
            invocation: InvocationId::generate(),
            after: None,
        }),
    )
    .await?
    {
        Response::Attached(a) => a,
        other => return Err(format!("attach: {other:?}").into()),
    };

    let out_a = submit_and_collect(&mut client, &attachment, Some("a"), "hello").await?;
    assert!(matches!(out_a, ExecutionOutcome::Completed { .. }));
    let out_b = submit_and_collect(&mut client, &attachment, Some("b"), "hello").await?;
    assert!(matches!(out_b, ExecutionOutcome::Completed { .. }));
    assert_eq!(
        models.lock().await.clone(),
        vec!["gpt-6.3-astra".to_owned(), "gpt-6.2-astra".to_owned()]
    );
    assert_eq!(calls.load(Ordering::Relaxed), 2);

    let Err(err) = submit_and_collect(&mut client, &attachment, Some("missing"), "hello").await
    else {
        return Err("missing alias should fail".into());
    };
    let err = err.to_string();
    assert!(
        err.contains("rejected")
            || err.contains("Rejected")
            || err.contains("unknown")
            || err.contains("binding")
    );
    assert_eq!(
        calls.load(Ordering::Relaxed),
        2,
        "unknown alias must not contact provider"
    );

    client.shutdown().await?;
    daemon.0.kill().ok();
    let _ = daemon.0.wait();
    Ok(())
}
