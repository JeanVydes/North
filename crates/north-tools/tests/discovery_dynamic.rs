//! Dynamic tool provider identity and stale-contribution regressions.
#![allow(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "tool fixtures implement the SDK AnyFunction boundary, whose arguments and schemas are serde_json values, and use valid fixture constants"
)]

#[path = "common/mod.rs"]
mod common;

use common::{extension_id, tool_name};
use norte_core::{AnyFunction, ToolContext, ToolOutput};
use north_tools::{
    ToolContribution, ToolId, ToolProvider, ToolProviderError, ToolSelection, ToolSelector,
    ToolSnapshot,
};
use serde_json::json;
use std::sync::Arc;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct DynamicProvider {
    current: std::sync::Mutex<Arc<dyn AnyFunction>>,
}

#[async_trait::async_trait]
impl ToolProvider for DynamicProvider {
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

    fn permits_contribution(
        &self,
        _name: &norte_core::ToolName,
        function: &Arc<dyn AnyFunction>,
    ) -> bool {
        self.current
            .lock()
            .is_ok_and(|current| Arc::ptr_eq(&current, function))
    }
}

#[tokio::test]
async fn republishing_a_name_does_not_reactivate_the_old_executor() -> Check {
    let (old, _) = common::StubTool::new("search", ToolOutput::text("old"));
    let old: Arc<dyn AnyFunction> = Arc::new(old);
    let provider = Arc::new(DynamicProvider {
        current: std::sync::Mutex::new(Arc::clone(&old)),
    });
    let service: Arc<dyn ToolProvider> = Arc::clone(&provider) as Arc<dyn ToolProvider>;
    let reference = north_extension_api::ProvidedServiceRef {
        provider: extension_id("dynamic"),
        service,
    };
    let before = ToolSnapshot::collect(std::slice::from_ref(&reference)).await?;
    let selection = ToolSelection {
        include: vec![ToolSelector::Extension(extension_id("dynamic"))],
        ..ToolSelection::default()
    };
    let old_registry = before.compose(&selection)?;
    let context = ToolContext::new();
    let first = old_registry
        .execute(&context, &tool_name("search"), json!({}))
        .await?;
    assert!(matches!(
        first.parts.first(),
        Some(norte_core::Part::Text(part)) if part.text == "old"
    ));

    let (replacement, _) = common::StubTool::new("search", ToolOutput::text("new"));
    let replacement: Arc<dyn AnyFunction> = Arc::new(replacement);
    if let Ok(mut current) = provider.current.lock() {
        *current = Arc::clone(&replacement);
    }
    // The captured old executor is no longer authorized even though the
    // provider publishes the same tool name again, for execution and for
    // disclosure alike.
    assert!(
        old_registry
            .execute(&context, &tool_name("search"), json!({}))
            .await
            .is_err()
    );
    assert!(!before.permits_disclosure(&ToolId {
        extension: extension_id("dynamic"),
        name: tool_name("search"),
    }));
    let after = ToolSnapshot::collect(&[reference]).await?;
    let new_registry = after.compose(&selection)?;
    let output = new_registry
        .execute(&context, &tool_name("search"), json!({}))
        .await?;
    assert!(matches!(
        output.parts.first(),
        Some(norte_core::Part::Text(part)) if part.text == "new"
    ));
    Ok(())
}
