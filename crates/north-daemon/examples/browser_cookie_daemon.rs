//! Minimal loopback `north-daemon` fixture with opt-in cookie session auth for browser E2E tests.
//!
//! Usage: `browser_cookie_daemon <listen-addr> <allowed-origin> <bearer-token>`
#![cfg(target_os = "linux")]

use norte_core::{
    ContinuityAdapter, GenerationCapabilities, Model, ModelId, ModelRef, ModelRequest, ModelStream,
    ProviderId, no_continuity::NoContinuity,
};
use north_daemon::{
    CookieSecurity, CookieSessionPolicy, DEFAULT_COOKIE_NAME, RuntimeSettings, run_with_cookies,
};
use north_domain::{Scope, StandardScope};
use north_operation_api::{OperationRegistry, ScopeCheck};
use north_runtime::{Owner, PrincipalId, ScopeId};
use std::{net::SocketAddr, num::NonZeroUsize, sync::Arc, time::Duration};

struct Idle(ModelRef, GenerationCapabilities);

#[async_trait::async_trait]
impl Model for Idle {
    fn reference(&self) -> &ModelRef {
        &self.0
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        &self.1
    }
    fn continuity(&self) -> &dyn ContinuityAdapter {
        &NoContinuity
    }
    async fn stream(&self, _: ModelRequest) -> norte_core::Result<ModelStream> {
        Ok(Box::pin(futures_util::stream::empty()))
    }
}

fn allow_discover(check: &ScopeCheck) -> bool {
    matches!(check.scope, Scope::Standard(StandardScope::Discover))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let addr: SocketAddr = args
        .next()
        .unwrap_or_else(|| "127.0.0.1:18444".into())
        .parse()?;
    let origin = args
        .next()
        .unwrap_or_else(|| "http://127.0.0.1:18445".into());
    let bearer = args
        .next()
        .unwrap_or_else(|| "north-browser-e2e-fixture-token-0001".into());
    let agents_dir = tempfile::tempdir()?;
    std::fs::create_dir_all(agents_dir.path().join("agents"))?;
    std::fs::write(
        agents_dir.path().join("agents/north.toml"),
        "id = \"north\"\nname = \"North\"\n[instructions]\ntext = \"fixture\"\n",
    )?;
    let agents: Arc<dyn north_agents::AgentRegistry> =
        north_agents::load_registry(agents_dir.path())?;
    let policy = CookieSessionPolicy::new(
        DEFAULT_COOKIE_NAME,
        [origin],
        CookieSecurity::LoopbackHttp,
        NonZeroUsize::new(16).ok_or("nonzero")?,
        Duration::from_secs(60),
    )?;
    let settings = RuntimeSettings {
        listen: addr,
        bearer,
        owner: Owner::new(PrincipalId::new("owner")?, ScopeId::new("local")?),
        parallelism: NonZeroUsize::MIN,
        recovery_bound: NonZeroUsize::MIN,
    };
    let model = ModelRef::new(ProviderId::new("fixture")?, ModelId::new("idle")?);
    Box::pin(run_with_cookies(
        settings,
        north_store_memory::Memory::new(),
        Idle(model, GenerationCapabilities::default()),
        [0; 32],
        agents,
        Some(policy),
        async {
            let _ = tokio::signal::ctrl_c().await;
        },
        |_| Ok((OperationRegistry::new(1, 1024, 1024), allow_discover)),
    ))
    .await
}
