//! Typed test extensions shared by the registry acceptance cases.

use async_trait::async_trait;
use north_extension_api::{Extension, ExtensionContext, ExtensionError, ServiceContract};
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
pub(super) struct Counter {
    pub(super) label: &'static str,
    pub(super) value: AtomicU64,
    pub(super) log: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
pub(super) trait TestService: Send + Sync {
    fn label(&self) -> &'static str;
    fn add(&self, amount: u64) -> u64;
    fn value(&self) -> u64;
    fn record(&self, entry: &str);
}

#[async_trait]
impl TestService for Counter {
    fn label(&self) -> &'static str {
        self.label
    }
    fn add(&self, amount: u64) -> u64 {
        let previous = self.value.fetch_add(amount, Ordering::Relaxed);
        previous.saturating_add(amount)
    }
    fn value(&self) -> u64 {
        self.value.load(Ordering::Relaxed)
    }
    fn record(&self, entry: &str) {
        if let Ok(mut log) = self.log.lock() {
            log.push(entry.to_owned());
        }
    }
}

pub(super) trait OtherService: Send + Sync {}

impl OtherService for Counter {}

pub(super) struct ContractA;
impl ServiceContract for ContractA {
    type Service = dyn TestService;
    const ID: &'static str = "test.service";
    const VERSION: &'static str = "0.1.0";
}

pub(super) struct ContractB;
impl ServiceContract for ContractB {
    type Service = dyn OtherService;
    const ID: &'static str = "test.service";
    const VERSION: &'static str = "0.1.0";
}

struct LabeledProvider {
    label: &'static str,
    counter: Option<Arc<Counter>>,
    directory: Option<PathBuf>,
}

#[async_trait]
impl Extension for LabeledProvider {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        self.directory = Some(context.directory().root().to_path_buf());
        let counter = Arc::new(Counter {
            label: self.label,
            value: AtomicU64::new(0),
            log: Arc::new(Mutex::new(Vec::new())),
        });
        let service: Arc<dyn TestService> = counter.clone();
        context.publish::<ContractA>(service)?;
        counter.record(&format!("{}:init", self.label));
        self.counter = Some(counter);
        Ok(())
    }

    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        if let Some(counter) = self.counter.take() {
            counter.record(&format!("{}:shutdown", self.label));
            if let Ok(log) = counter.log.lock() {
                let text = format!("{}\n", log.join("\n"));
                if let Some(dir) = &self.directory {
                    let _ = std::fs::write(dir.join("calls.log"), text);
                }
            }
        }
        Ok(())
    }
}

pub(super) fn alpha_factory() -> Box<dyn Extension> {
    Box::new(LabeledProvider {
        label: "alpha",
        counter: None,
        directory: None,
    })
}

pub(super) fn zeta_factory() -> Box<dyn Extension> {
    Box::new(LabeledProvider {
        label: "zeta",
        counter: None,
        directory: None,
    })
}

#[derive(Default)]
struct CollectConsumer {
    service: Option<Arc<dyn TestService>>,
}

#[async_trait]
impl Extension for CollectConsumer {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        let service = context.require::<ContractA>()?;
        service.record("consumer:init");
        let value = service.add(3);
        std::fs::write(
            context.directory().root().join("result.txt"),
            format!("{value}\n"),
        )
        .map_err(|_| ExtensionError::message("result write failed"))?;
        self.service = Some(service);
        Ok(())
    }

    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        if let Some(service) = &self.service {
            service.record("consumer:shutdown");
        }
        Ok(())
    }
}

pub(super) fn consumer_factory() -> Box<dyn Extension> {
    Box::new(CollectConsumer::default())
}

#[derive(Default)]
struct Observer {
    service: Option<Arc<dyn TestService>>,
}

#[async_trait]
impl Extension for Observer {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        if let Some(service) = context.optional::<ContractA>()? {
            service.record("observer:init");
            let value = service.value();
            std::fs::write(
                context.directory().root().join("result.txt"),
                format!("{value}\n"),
            )
            .map_err(|_| ExtensionError::message("result write failed"))?;
            self.service = Some(service);
        }
        Ok(())
    }

    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        if let Some(service) = &self.service {
            service.record("observer:shutdown");
        }
        Ok(())
    }
}

pub(super) fn observer_factory() -> Box<dyn Extension> {
    Box::new(Observer::default())
}
