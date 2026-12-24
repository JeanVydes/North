//! Corrective findings CT-02 and CT-04: bounded discovery and identity.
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
use norte_core::{AnyFunction, Result as SdkResult, ToolContext, ToolOutput};
use north_tools::{
    DiscoveryLimits, ToolAlias, ToolCompositionError, ToolContribution, ToolId, ToolProvider,
    ToolProviderError, ToolSelection, ToolSelector, ToolSnapshot,
};
use serde_json::{Value, json};
use std::error::Error as _;
use std::sync::Arc;
use std::time::Duration;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Blocked;

#[async_trait::async_trait]
impl ToolProvider for Blocked {
    async fn tools(&self) -> Result<Vec<ToolContribution>, ToolProviderError> {
        std::future::pending::<()>().await;
        Ok(Vec::new())
    }
}

struct Cancelling;

#[async_trait::async_trait]
impl ToolProvider for Cancelling {
    async fn tools(&self) -> Result<Vec<ToolContribution>, ToolProviderError> {
        Err(ToolProviderError::Cancelled)
    }
}

fn provider_of<P: ToolProvider + 'static>(
    extension: &str,
    provider: Arc<P>,
) -> north_extension_api::ProvidedServiceRef<north_tools::ToolProviderContract> {
    north_extension_api::ProvidedServiceRef {
        provider: extension_id(extension),
        service: provider,
    }
}

#[tokio::test]
async fn discovery_is_bounded_and_failures_stay_distinct() -> Check {
    let limits = DiscoveryLimits::default().with_wait(Duration::from_millis(50));
    let blocked =
        ToolSnapshot::collect_with(&[provider_of("blocked", Arc::new(Blocked))], &limits).await;
    assert!(matches!(
        blocked,
        Err(ToolCompositionError::DiscoveryTimeout { .. })
    ));

    let cancelling =
        ToolSnapshot::collect_with(&[provider_of("cancelling", Arc::new(Cancelling))], &limits)
            .await;
    assert!(matches!(
        cancelling,
        Err(ToolCompositionError::ProviderCancelled { .. })
    ));

    let failing = StubProvider::with(vec![]);
    failing.fail("down");
    let failing = ToolSnapshot::collect_with(&[provider_ref("failing", failing)], &limits).await;
    assert!(matches!(
        failing,
        Err(ToolCompositionError::ProviderUnavailable { .. })
    ));

    let many: Vec<ToolContribution> = (0..300)
        .map(|index| {
            let (tool, _) = common::StubTool::new(&format!("tool{index}"), ToolOutput::text("x"));
            contribution(&[], Arc::new(tool))
        })
        .collect();
    let excessive =
        ToolSnapshot::collect_with(&[provider_ref("many", StubProvider::with(many))], &limits)
            .await;
    assert!(matches!(
        excessive,
        Err(ToolCompositionError::DiscoveryLimit(_))
    ));

    let huge = ToolContribution {
        function: Arc::new(HugeSchema),
        groups: std::collections::BTreeSet::new(),
    };
    let oversized = ToolSnapshot::collect_with(
        &[provider_ref("huge", StubProvider::with(vec![huge]))],
        &limits,
    )
    .await;
    assert!(matches!(
        oversized,
        Err(ToolCompositionError::DiscoveryLimit(_))
    ));
    Ok(())
}

#[derive(Debug)]
struct HugeSchema;

#[async_trait::async_trait]
impl AnyFunction for HugeSchema {
    fn name(&self) -> &'static str {
        "huge"
    }
    fn description(&self) -> &'static str {
        "huge"
    }
    fn parameters_schema(&self) -> &Value {
        static SCHEMA: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
        SCHEMA.get_or_init(|| json!({"type": "object", "pad": "x".repeat(9 * 1024 * 1024)}))
    }
    async fn execute(&self, _: &ToolContext, _: &Value) -> SdkResult<ToolOutput> {
        Ok(ToolOutput::text("never"))
    }
}

#[derive(Debug)]
struct SecretError;

impl std::fmt::Display for SecretError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("bearer SYNTHETIC-SECRET-TOKEN")
    }
}

impl std::error::Error for SecretError {}

#[tokio::test]
async fn provider_payloads_are_redacted() -> Check {
    struct Leaking;
    #[async_trait::async_trait]
    impl ToolProvider for Leaking {
        async fn tools(&self) -> Result<Vec<ToolContribution>, ToolProviderError> {
            Err(ToolProviderError::unavailable(SecretError))
        }
    }
    let error = ToolSnapshot::collect(&[provider_of("leaking", Arc::new(Leaking))])
        .await
        .err()
        .ok_or("provider must fail")?;
    let debug = format!("{error:?}");
    let display = error.to_string();
    assert!(!debug.contains("SYNTHETIC-SECRET-TOKEN"), "{debug}");
    assert!(!display.contains("SYNTHETIC-SECRET-TOKEN"), "{display}");
    // Causes remain reachable at deliberate diagnostic boundaries.
    let mut source = error.source();
    let mut found = false;
    while let Some(cause) = source {
        if cause.downcast_ref::<SecretError>().is_some() {
            found = true;
            break;
        }
        source = cause.source();
    }
    assert!(found, "original cause must stay reachable");
    Ok(())
}

#[tokio::test]
async fn exposed_names_resolve_to_their_original_identities() -> Check {
    let first = StubProvider::with(vec![{
        let (tool, _) = common::StubTool::new("search", ToolOutput::text("from first"));
        contribution(&[], Arc::new(tool))
    }]);
    let second = StubProvider::with(vec![{
        let (tool, _) = common::StubTool::new("search", ToolOutput::text("from second"));
        contribution(&[], Arc::new(tool))
    }]);
    let snapshot =
        ToolSnapshot::collect(&[provider_ref("first", first), provider_ref("second", second)])
            .await?;
    let first_id = ToolId {
        extension: extension_id("first"),
        name: tool_name("search"),
    };
    let second_id = ToolId {
        extension: extension_id("second"),
        name: tool_name("search"),
    };
    let composed = snapshot.compose_resolved(&ToolSelection {
        include: vec![
            ToolSelector::Extension(extension_id("first")),
            ToolSelector::Extension(extension_id("second")),
        ],
        exclude: Vec::new(),
        aliases: vec![
            ToolAlias {
                tool: first_id.clone(),
                exposed_name: tool_name("file_search"),
            },
            ToolAlias {
                tool: second_id.clone(),
                exposed_name: tool_name("web_search"),
            },
        ],
    })?;
    assert_eq!(
        composed.identity(&tool_name("file_search")),
        Some(&first_id)
    );
    assert_eq!(
        composed.identity(&tool_name("web_search")),
        Some(&second_id)
    );
    let context = ToolContext::new();
    let first = composed
        .registry()
        .execute(&context, &tool_name("file_search"), json!({}))
        .await?;
    let second = composed
        .registry()
        .execute(&context, &tool_name("web_search"), json!({}))
        .await?;
    let text = |output: &ToolOutput| -> String {
        match output.parts.first() {
            Some(norte_core::Part::Text(part)) => part.text.clone(),
            _ => String::new(),
        }
    };
    assert_eq!(text(&first), "from first");
    assert_eq!(text(&second), "from second");
    Ok(())
}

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

struct Delayed(Duration);

#[async_trait::async_trait]
impl ToolProvider for Delayed {
    async fn tools(&self) -> Result<Vec<ToolContribution>, ToolProviderError> {
        tokio::time::sleep(self.0).await;
        let (tool, _) = common::StubTool::new("delayed", ToolOutput::text("ok"));
        Ok(vec![contribution(&[], Arc::new(tool))])
    }
}

#[tokio::test]
async fn aggregate_discovery_wait_is_bounded() -> Check {
    let limits = DiscoveryLimits::default()
        .with_wait(Duration::from_secs(30))
        .with_total_wait(Duration::from_millis(50));
    let started = std::time::Instant::now();
    let result =
        ToolSnapshot::collect_with(&[provider_of("blocked", Arc::new(Blocked))], &limits).await;
    assert!(matches!(
        result,
        Err(ToolCompositionError::DiscoveryTimeout { .. })
    ));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "aggregate deadline was not enforced"
    );
    assert_eq!(
        DiscoveryLimits::default().total_wait(),
        Duration::from_secs(60)
    );
    Ok(())
}

#[tokio::test]
async fn aggregate_discovery_wait_covers_multiple_providers() -> Check {
    let limits = DiscoveryLimits::default()
        .with_wait(Duration::from_secs(30))
        .with_total_wait(Duration::from_millis(120));
    let started = std::time::Instant::now();
    let result = ToolSnapshot::collect_with(
        &[
            provider_of("first", Arc::new(Delayed(Duration::from_millis(60)))),
            provider_of("second", Arc::new(Delayed(Duration::from_millis(500)))),
        ],
        &limits,
    )
    .await;
    assert!(matches!(
        result,
        Err(ToolCompositionError::DiscoveryTimeout { provider })
            if provider == extension_id("second")
    ));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "aggregate deadline was not shared across providers"
    );
    Ok(())
}
