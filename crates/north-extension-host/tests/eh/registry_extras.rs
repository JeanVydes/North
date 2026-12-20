//! Additional test extensions for failure-path registry cases.

use super::registry_types::{ContractA, ContractB, Counter, TestService};
use async_trait::async_trait;
use north_extension_api::{Extension, ExtensionContext, ExtensionError};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
#[derive(Default)]
struct Failing {
    service: Option<Arc<dyn TestService>>,
    directory: Option<PathBuf>,
}

#[async_trait]
impl Extension for Failing {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        self.directory = Some(context.directory().root().to_path_buf());
        let service = context.require::<ContractA>()?;
        service.record("failing:init");
        self.service = Some(service);
        Err(ExtensionError::message("boom"))
    }

    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        if let Some(service) = &self.service {
            service.record("failing:shutdown");
        }
        if let Some(dir) = &self.directory {
            let _ = std::fs::write(dir.join("shutdown.txt"), "failing\n");
        }
        Ok(())
    }
}

pub(super) fn failing_factory() -> Box<dyn Extension> {
    Box::new(Failing::default())
}

#[derive(Default)]
struct Silent;

#[async_trait]
impl Extension for Silent {
    async fn initialize(
        &mut self,
        _context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        Ok(())
    }
    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        Ok(())
    }
}

pub(super) fn silent_factory() -> Box<dyn Extension> {
    Box::new(Silent)
}

#[derive(Default)]
struct UndeclaredPublisher;

#[async_trait]
impl Extension for UndeclaredPublisher {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        let counter = Arc::new(Counter::new("rogue", Arc::new(Mutex::new(Vec::new()))));
        let service: Arc<dyn TestService> = counter;
        context.publish::<ContractA>(service)?;
        Ok(())
    }
    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        Ok(())
    }
}

pub(super) fn rogue_factory() -> Box<dyn Extension> {
    Box::new(UndeclaredPublisher)
}

#[derive(Default)]
struct MismatchConsumer;

#[async_trait]
impl Extension for MismatchConsumer {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        let _service = context.require::<ContractB>()?;
        Ok(())
    }
    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        Ok(())
    }
}

pub(super) fn mismatch_factory() -> Box<dyn Extension> {
    Box::new(MismatchConsumer)
}

#[derive(Default)]
struct MultiConsumer;

#[async_trait]
impl Extension for MultiConsumer {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        let services = context.require_all::<ContractA>()?;
        let labels: Vec<&str> = services.iter().map(|s| s.label()).collect();
        std::fs::write(
            context.directory().root().join("labels.txt"),
            format!("{}\n", labels.join(",")),
        )
        .map_err(|_| ExtensionError::message("labels write failed"))?;
        Ok(())
    }
    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        Ok(())
    }
}

pub(super) fn multi_factory() -> Box<dyn Extension> {
    Box::new(MultiConsumer)
}

#[derive(Default)]
struct GreedyConsumer;

#[async_trait]
impl Extension for GreedyConsumer {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        let _service = context.require::<ContractA>()?;
        Ok(())
    }
    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        Ok(())
    }
}

pub(super) fn greedy_factory() -> Box<dyn Extension> {
    Box::new(GreedyConsumer)
}

#[derive(Default)]
struct PublishOnlyProvider {
    weak: Option<Weak<Counter>>,
    directory: Option<PathBuf>,
}

#[async_trait]
impl Extension for PublishOnlyProvider {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        let directory = context.directory().root().to_path_buf();
        let counter = Arc::new(Counter::with_drop_marker(
            "solo",
            Arc::new(Mutex::new(Vec::new())),
            directory.join("dropped.txt"),
        ));
        self.weak = Some(Arc::downgrade(&counter));
        self.directory = Some(directory);
        let service: Arc<dyn TestService> = counter;
        context.publish::<ContractA>(service)?;
        Ok(())
    }

    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        if let Some(directory) = &self.directory {
            let state = match self.weak.as_ref().and_then(Weak::upgrade) {
                Some(counter) => {
                    counter.record("solo:shutdown");
                    "alive"
                }
                None => "dead",
            };
            let _ = std::fs::write(directory.join("alive.txt"), format!("{state}\n"));
        }
        Ok(())
    }
}

pub(super) fn solo_factory() -> Box<dyn Extension> {
    Box::new(PublishOnlyProvider::default())
}
