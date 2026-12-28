//! Loopback cookie/bearer daemon used by `tests/wasm_interop.py` and `tests/wasm_node_interop.py`.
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
    async fn stream(&self, req: ModelRequest) -> norte_core::Result<ModelStream> {
        let slow = req.messages.iter().any(|m| {
            m.parts.iter().any(
                |p| matches!(p, norte_core::Part::Text(t) if t.text.contains("slow-wasm-cancel")),
            )
        });
        if slow {
            let items: Vec<norte_core::Result<StreamEvent>> = (0..40)
                .map(|i| {
                    Ok(StreamEvent::TextDelta {
                        index: 0,
                        text: format!("chunk-{i} "),
                    })
                })
                .chain(std::iter::once(Ok(StreamEvent::Finish(FinishReason::Stop))))
                .collect();
            let stream = futures_util::stream::unfold(items.into_iter(), |mut iter| async move {
                let next = iter.next()?;
                tokio::time::sleep(Duration::from_millis(80)).await;
                Some((next, iter))
            });
            return Ok(Box::pin(stream));
        }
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
    let bearer = std::env::var("NORTH_DAEMON_TOKEN")?;
    let listen: SocketAddr = std::env::var("NORTH_WASM_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:0".to_owned())
        .parse()?;
    let cookie_policy = match std::env::var("NORTH_WASM_ORIGIN") {
        Ok(origin) if !origin.is_empty() => Some(CookieSessionPolicy::new(
            DEFAULT_COOKIE_NAME,
            [origin],
            CookieSecurity::LoopbackHttp,
            NonZeroUsize::new(8).unwrap_or(NonZeroUsize::MIN),
            Duration::from_secs(300),
        )?),
        _ => None,
    };
    let settings = RuntimeSettings {
        listen,
        bearer,
        owner: Owner::new(PrincipalId::new("wasm")?, ScopeId::new("interop")?),
        parallelism: NonZeroUsize::new(4).unwrap_or(NonZeroUsize::MIN),
        recovery_bound: NonZeroUsize::new(8).unwrap_or(NonZeroUsize::MIN),
    };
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
        cookie_policy,
        stop.cancelled_owned(),
        |_| Ok((OperationRegistry::new(8, 1024, 1024), allow_discover)),
    )
    .await
}
