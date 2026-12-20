//! Example observer extension: receives the same service instance optionally.

use async_trait::async_trait;
use example_provider::{ExampleContract, ExampleService};
use north_extension_api::{Extension, ExtensionContext, ExtensionError};
use std::sync::Arc;

/// Observer extension state.
#[derive(Default)]
struct ObserverExtension {
    service: Option<Arc<dyn ExampleService>>,
}

#[async_trait]
impl Extension for ObserverExtension {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        if let Some(service) = context.optional::<ExampleContract>()? {
            service.record("observer:init".to_owned()).await?;
            let value = service.value().await?;
            let result = format!("{value}\n");
            std::fs::write(context.directory().root().join("result.txt"), result)
                .map_err(|_| ExtensionError::message("observer result write failed"))?;
            self.service = Some(service);
        }
        Ok(())
    }

    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        if let Some(service) = &self.service {
            service.record("observer:shutdown".to_owned()).await?;
        }
        Ok(())
    }
}

/// Fixed conventional factory for this package.
pub fn extension() -> Box<dyn Extension> {
    Box::new(ObserverExtension::default())
}
