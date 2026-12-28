//! Loopback cookie-auth daemon used exclusively by `tests/wasm_interop.py`.
#![cfg(target_os = "linux")]

use std::{net::SocketAddr, num::NonZeroUsize, time::Duration};

use norte_core::{
    ContinuityAdapter, FinishReason, GenerationCapabilities, Model, ModelId, ModelRef,
    ModelRequest, ModelStream, ProviderId, StreamEvent, no_continuity::NoContinuity,
};
use north_daemon::{
    CookieSecurity, CookieSessionPolicy, DEFAULT_COOKIE_NAME, RuntimeSettings, run_with_cookies,
};
use north_domain::{Scope, StandardScope};
use north_operation_api::{OperationRegistry, ScopeCheck};
use north_runtime::{Owner, PrincipalId, ScopeId};
use north_store_memory::Memory;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

struct StreamModel(ModelRef, GenerationCapabilities);

#[async_trait::async_trait]
impl Model for StreamModel {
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
        Ok(Box::pin(futures_util::stream::iter(vec![
            Ok(StreamEvent::TextDelta {
                index: 0,
                text: "hello-".to_owned(),
            }),
            Ok(StreamEvent::TextDelta {
                index: 0,
                text: "from-wasm".to_owned(),
            }),
            Ok(StreamEvent::Finish(FinishReason::Stop)),
        ])))
    }
}

fn allow_discover(check: &ScopeCheck) -> bool {
    matches!(check.scope, Scope::Standard(StandardScope::Discover))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let origin = std::env::var("NORTH_WASM_ORIGIN")?;
    let bearer = std::env::var("NORTH_DAEMON_TOKEN")?;
    let listen: SocketAddr = std::env::var("NORTH_WASM_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:0".to_owned())
        .parse()?;
    let listener = TcpListener::bind(listen).await?;
    let addr = listener.local_addr()?;
    drop(listener);
    let settings = RuntimeSettings {
        listen: addr,
        bearer,
        owner: Owner::new(PrincipalId::new("wasm")?, ScopeId::new("interop")?),
        parallelism: NonZeroUsize::new(2).unwrap_or(NonZeroUsize::MIN),
        recovery_bound: NonZeroUsize::new(8).unwrap_or(NonZeroUsize::MIN),
    };
    let policy = CookieSessionPolicy::new(
        DEFAULT_COOKIE_NAME,
        [origin],
        CookieSecurity::LoopbackHttp,
        NonZeroUsize::new(4).unwrap_or(NonZeroUsize::MIN),
        Duration::from_secs(300),
    )?;
    let model = StreamModel(
        ModelRef::new(ProviderId::new("wasm")?, ModelId::new("echo")?),
        GenerationCapabilities::default(),
    );
    let agents_dir = tempfile::tempdir()?;
    std::fs::create_dir_all(agents_dir.path().join("agents"))?;
    std::fs::write(
        agents_dir.path().join("agents/north.toml"),
        "id = \"north\"\nname = \"North\"\n[instructions]\ntext = \"fixture\"\n",
    )?;
    let agents = north_agents::load_registry(agents_dir.path())?;
    let stop = CancellationToken::new();
    let stop_sig = stop.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        stop_sig.cancel();
    });
    run_with_cookies(
        settings,
        Memory::new(),
        model,
        [1; 32],
        agents,
        Some(policy),
        stop.cancelled_owned(),
        |_| Ok((OperationRegistry::new(8, 1024, 1024), allow_discover)),
    )
    .await
}
