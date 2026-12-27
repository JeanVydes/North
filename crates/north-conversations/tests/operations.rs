//! Standard remote conversation operations over the real daemon/client
//! carrier, served by an in-memory test backend through the standard
//! adapter. The wire contract is the North standard; the backend is an
//! interchangeable test fixture, never part of the contract.
#![cfg(target_os = "linux")]
#![allow(
    clippy::disallowed_types,
    reason = "wire test compares the canonical JSON arguments produced by the model"
)]

mod common;
#[path = "operations/message.rs"]
mod message;
#[path = "operations/standard.rs"]
mod standard;
#[path = "operations/support.rs"]
mod support;
#[path = "operations/writer_release.rs"]
mod writer_release;

use north_daemon::{RuntimeSettings, run};
use north_runtime::{Owner, PrincipalId, ScopeId};
use raep_net::Endpoint;
use std::{net::SocketAddr, num::NonZeroUsize, time::Duration};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

type Check = support::Check;

#[tokio::test]
async fn standard_conversation_operations_over_the_real_carrier() -> Check {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let listen: SocketAddr = listener.local_addr()?;
    drop(listener);
    let endpoint = Endpoint::new(&format!("http://{listen}"), support::TOKEN)?;
    let settings = RuntimeSettings {
        listen,
        bearer: support::TOKEN.into(),
        owner: Owner::new(PrincipalId::new("owner")?, ScopeId::new("local")?),
        parallelism: NonZeroUsize::MIN,
        recovery_bound: NonZeroUsize::MIN,
    };
    let (store, seeded) = support::seeded_store()?;
    let operations = support::registry(std::sync::Arc::clone(&store))?;
    let model = norte_core::ModelRef::new(
        norte_core::ProviderId::new("fixture")?,
        norte_core::ModelId::new("idle")?,
    );
    let stop = CancellationToken::new();
    let (ready, start) = tokio::sync::oneshot::channel();
    let server = run(
        settings,
        north_store_memory::Memory::new(),
        support::Idle(model, norte_core::GenerationCapabilities::default()),
        [0; 32],
        north_agents::empty_registry(),
        stop.clone().cancelled_owned(),
        move |_| {
            ready
                .send(())
                .map_err(|()| "client readiness receiver closed")?;
            Ok((operations, support::permits))
        },
    );
    let client = async {
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            start.await?;
            standard::exercise(endpoint.clone(), seeded, store).await
        })
        .await;
        stop.cancel();
        result
    };
    let joined = Box::pin(async { tokio::join!(server, client) });
    let (server, client) = tokio::time::timeout(Duration::from_secs(20), joined).await?;
    server?;
    client??;
    Ok(())
}
