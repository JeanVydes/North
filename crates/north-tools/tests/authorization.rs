//! Execution and disclosure authorization oracles.
#![allow(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "tool fixtures implement the SDK AnyFunction boundary, whose arguments and schemas are serde_json values, and use valid fixture constants"
)]

#[path = "common/mod.rs"]
mod common;

use common::{StubProvider, contribution, extension_id, provider_ref, tool_name};
use norte_core::{AnyFunction, ToolName, ToolOutput};
use north_tools::{
    ToolContribution, ToolProvider, ToolProviderError, ToolSelection, ToolSelector, ToolSnapshot,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct PolicyProvider {
    current: Mutex<Arc<dyn AnyFunction>>,
    execution: AtomicBool,
    disclosure: AtomicBool,
}

impl PolicyProvider {
    fn new(function: Arc<dyn AnyFunction>) -> Self {
        Self {
            current: Mutex::new(function),
            execution: AtomicBool::new(true),
            disclosure: AtomicBool::new(true),
        }
    }
}

#[async_trait::async_trait]
impl ToolProvider for PolicyProvider {
    async fn tools(&self) -> Result<Vec<ToolContribution>, ToolProviderError> {
        let function = self
            .current
            .lock()
            .map_err(|_| ToolProviderError::WorkerStopped)?
            .clone();
        Ok(vec![ToolContribution {
            function,
            groups: std::collections::BTreeSet::new(),
        }])
    }

    fn permits_contribution(&self, _name: &ToolName, function: &Arc<dyn AnyFunction>) -> bool {
        self.execution.load(Ordering::SeqCst)
            && self
                .current
                .lock()
                .is_ok_and(|current| Arc::ptr_eq(&current, function))
    }

    fn permits_disclosure(&self, _name: &ToolName) -> bool {
        self.disclosure.load(Ordering::SeqCst)
    }
}

struct IndependentDisclosure;

#[async_trait::async_trait]
impl ToolProvider for IndependentDisclosure {
    async fn tools(&self) -> Result<Vec<ToolContribution>, ToolProviderError> {
        let (tool, _) = common::StubTool::new("search", ToolOutput::text("independent"));
        Ok(vec![contribution(&[], Arc::new(tool))])
    }

    fn permits_contribution(&self, _name: &ToolName, _function: &Arc<dyn AnyFunction>) -> bool {
        false
    }

    fn permits_disclosure_contribution(
        &self,
        _name: &ToolName,
        _function: &Arc<dyn AnyFunction>,
    ) -> bool {
        true
    }
}

fn selection() -> ToolSelection {
    ToolSelection {
        include: vec![ToolSelector::Extension(extension_id("policy"))],
        ..ToolSelection::default()
    }
}

#[tokio::test]
async fn execution_and_disclosure_are_distinct_and_default_disclosure_tracks_capture() -> Check {
    let (tool, _) = common::StubTool::new("search", ToolOutput::text("old"));
    let old: Arc<dyn AnyFunction> = Arc::new(tool);
    let provider = Arc::new(PolicyProvider::new(Arc::clone(&old)));
    let service: Arc<dyn ToolProvider> = provider.clone();
    let reference = north_extension_api::ProvidedServiceRef {
        provider: extension_id("policy"),
        service,
    };
    let snapshot = ToolSnapshot::collect(std::slice::from_ref(&reference)).await?;
    let composed = snapshot.compose_resolved(&selection())?;
    let exposed = tool_name("search");
    let access = composed.access(&exposed).ok_or("missing access")?;

    assert!(composed.permits_execution(&exposed));
    assert!(composed.permits_disclosure(&exposed));
    assert!(access.permits_execution());
    assert!(access.permits_disclosure());
    assert!(access.permits_progress());

    provider.disclosure.store(false, Ordering::SeqCst);
    assert!(composed.permits_execution(&exposed));
    assert!(!composed.permits_disclosure(&exposed));
    assert!(access.permits_execution());
    assert!(!access.permits_disclosure());
    assert!(!access.permits_progress());

    provider.disclosure.store(true, Ordering::SeqCst);
    let (replacement, _) = common::StubTool::new("search", ToolOutput::text("new"));
    let replacement: Arc<dyn AnyFunction> = Arc::new(replacement);
    if let Ok(mut current) = provider.current.lock() {
        *current = replacement;
    }
    // The default disclosure check does not trust the reused name: the old
    // captured contribution is rejected for both execution and disclosure.
    assert!(!composed.permits_execution(&exposed));
    assert!(!composed.permits_disclosure(&exposed));
    assert!(!access.permits_progress());
    let id = composed
        .identity(&exposed)
        .ok_or("missing identity")?
        .clone();
    assert!(!snapshot.permits_disclosure(&id));
    Ok(())
}

#[tokio::test]
async fn provider_can_grant_disclosure_independently_with_exact_capture() -> Check {
    let service: Arc<dyn ToolProvider> = Arc::new(IndependentDisclosure);
    let reference = north_extension_api::ProvidedServiceRef {
        provider: extension_id("policy"),
        service,
    };
    let snapshot = ToolSnapshot::collect(&[reference]).await?;
    let composed = snapshot.compose_resolved(&selection())?;
    let exposed = tool_name("search");
    let access = composed.access(&exposed).ok_or("missing access")?;
    assert!(!composed.permits_execution(&exposed));
    assert!(composed.permits_disclosure(&exposed));
    assert!(!access.permits_execution());
    assert!(access.permits_disclosure());
    assert!(!access.permits_progress());
    Ok(())
}

#[tokio::test]
async fn name_based_provider_defaults_preserve_single_grant() -> Check {
    let provider = StubProvider::with(vec![{
        let (tool, _) = common::StubTool::new("search", ToolOutput::text("ok"));
        contribution(&[], Arc::new(tool))
    }]);
    let snapshot = ToolSnapshot::collect(&[provider_ref("static", provider)]).await?;
    let composed = snapshot.compose_resolved(&ToolSelection {
        include: vec![ToolSelector::Extension(extension_id("static"))],
        ..ToolSelection::default()
    })?;
    let exposed = tool_name("search");
    assert!(composed.permits_execution(&exposed));
    assert!(composed.permits_disclosure(&exposed));
    Ok(())
}
