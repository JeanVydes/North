//! Experimental Linux host composition. The standard binary installs no operations.
#![cfg(target_os = "linux")]

mod config;
mod provider;
mod service;
mod wire;

pub use config::RuntimeSettings;
pub use provider::{ProviderConfig, ProviderError};
pub use service::run;
pub use service::start;
