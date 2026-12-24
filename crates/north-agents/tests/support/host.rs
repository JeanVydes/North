//! Direct registry loader for functional tests (Agents is a standard
//! North domain; no extension lifecycle is involved).
#![cfg(feature = "native")]
#![allow(dead_code, reason = "each test binary uses a subset of these helpers")]

use north_agents::AgentRegistry;
use std::sync::Arc;

/// Loads the real TOML agent registry from `root`.
pub async fn registry(root: &std::path::Path) -> Result<Arc<dyn AgentRegistry>, String> {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || north_agents::load_registry(&root))
        .await
        .map_err(|_| "agent configuration task failed".to_owned())?
        .map_err(|error| error.to_string())
}
