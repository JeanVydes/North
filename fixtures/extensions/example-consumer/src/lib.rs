//! Example consumer extension: injects the provider service and calls it.

use async_trait::async_trait;
use example_provider::{ExampleContract, ExampleService};
use north_extension_api::{Extension, ExtensionContext, ExtensionError};
use std::sync::Arc;

/// Consumer extension state.
#[derive(Default)]
struct ConsumerExtension {
    service: Option<Arc<dyn ExampleService>>,
}

#[async_trait]
impl Extension for ConsumerExtension {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        let service = context.require::<ExampleContract>()?;
        service.record("consumer:init".to_owned()).await?;
        let value = service.add(2).await?;
        let result = format!("{value}\n");
        std::fs::write(context.directory().root().join("result.txt"), result)
            .map_err(|_| ExtensionError::message("consumer result write failed"))?;
        self.service = Some(service);
        Ok(())
    }

    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        if let Some(service) = &self.service {
            service.record("consumer:shutdown".to_owned()).await?;
        }
        Ok(())
    }
}

/// Fixed conventional factory for this package.
pub fn extension() -> Box<dyn Extension> {
    Box::new(ConsumerExtension::default())
}
