//! Example provider extension: a bounded-channel service with its own worker.

use async_trait::async_trait;
use north_extension_api::{
    Extension, ExtensionContext, ExtensionError, ServiceContract,
};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio::task::JoinHandle;

/// Canonical example service contract.
pub struct ExampleContract;

impl ServiceContract for ExampleContract {
    type Service = dyn ExampleService;
    const ID: &'static str = "example.service";
    const VERSION: &'static str = "0.1.0";
}

/// The published example service operations.
#[async_trait]
pub trait ExampleService: Send + Sync {
    /// Adds to the counter and returns the new value.
    async fn add(&self, amount: u64) -> Result<u64, ExtensionError>;
    /// Returns the current counter value.
    async fn value(&self) -> Result<u64, ExtensionError>;
    /// Records one ordered lifecycle entry in the worker log.
    async fn record(&self, entry: String) -> Result<(), ExtensionError>;
}

enum Command {
    Add {
        amount: u64,
        reply: oneshot::Sender<u64>,
    },
    Value {
        reply: oneshot::Sender<u64>,
    },
    Record {
        entry: String,
    },
    Close {
        reply: oneshot::Sender<Vec<String>>,
    },
}

/// Channel-backed service handle owned by the provider extension.
pub struct ExampleHandle {
    tx: mpsc::Sender<Command>,
    worker: Mutex<Option<JoinHandle<Vec<String>>>>,
}

impl ExampleHandle {
    /// Creates the service and its internally owned worker.
    pub fn new() -> Self {
        let (tx, mut rx) = mpsc::channel::<Command>(16);
        let worker = tokio::spawn(async move {
            let mut value = 0_u64;
            let mut log: Vec<String> = Vec::new();
            while let Some(command) = rx.recv().await {
                match command {
                    Command::Add { amount, reply } => {
                        value = value.saturating_add(amount);
                        let _ = reply.send(value);
                    }
                    Command::Value { reply } => {
                        let _ = reply.send(value);
                    }
                    Command::Record { entry } => log.push(entry),
                    Command::Close { reply } => {
                        let _ = reply.send(log.clone());
                        break;
                    }
                }
            }
            log
        });
        Self {
            tx,
            worker: Mutex::new(Some(worker)),
        }
    }

    /// Closes the worker channel and collects its ordered log.
    pub async fn close(&self) -> Vec<String> {
        let (reply_tx, reply_rx) = oneshot::channel();
        let _ = self.tx.send(Command::Close { reply: reply_tx }).await;
        let log = reply_rx.await.unwrap_or_default();
        let taken = {
            let mut guard = self.worker.lock().await;
            guard.take()
        };
        match taken {
            Some(handle) => handle.await.unwrap_or(log),
            None => log,
        }
    }
}

#[async_trait]
impl ExampleService for ExampleHandle {
    async fn add(&self, amount: u64) -> Result<u64, ExtensionError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(Command::Add {
                amount,
                reply: reply_tx,
            })
            .await
            .map_err(|_| ExtensionError::message("example service closed"))?;
        reply_rx
            .await
            .map_err(|_| ExtensionError::message("example service closed"))
    }

    async fn value(&self) -> Result<u64, ExtensionError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(Command::Value { reply: reply_tx })
            .await
            .map_err(|_| ExtensionError::message("example service closed"))?;
        reply_rx
            .await
            .map_err(|_| ExtensionError::message("example service closed"))
    }

    async fn record(&self, entry: String) -> Result<(), ExtensionError> {
        self.tx
            .send(Command::Record { entry })
            .await
            .map_err(|_| ExtensionError::message("example service closed"))
    }
}

#[derive(Default)]
struct ProviderExtension {
    handle: Option<Arc<ExampleHandle>>,
    directory: Option<PathBuf>,
}

#[async_trait]
impl Extension for ProviderExtension {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        self.directory = Some(context.directory().root().to_path_buf());
        let handle = Arc::new(ExampleHandle::new());
        let service: Arc<dyn ExampleService> = handle.clone();
        context.publish::<ExampleContract>(service)?;
        handle.record("provider:init".to_owned()).await?;
        self.handle = Some(handle);
        Ok(())
    }

    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        if let Some(handle) = self.handle.take() {
            handle.record("provider:shutdown".to_owned()).await?;
            let log = handle.close().await;
            if let Some(directory) = &self.directory {
                let mut text = String::new();
                for entry in &log {
                    text.push_str(entry);
                    text.push('\n');
                }
                std::fs::write(directory.join("service.log"), text)
                    .map_err(|_| ExtensionError::message("provider log write failed"))?;
            }
        }
        Ok(())
    }
}

/// Fixed conventional factory for this package.
pub fn extension() -> Box<dyn Extension> {
    Box::new(ProviderExtension::default())
}
