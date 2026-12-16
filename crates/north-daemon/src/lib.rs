//! Experimental Linux host composition. The standard binary installs no operations.
#![cfg(target_os = "linux")]

mod config;
#[cfg(feature = "stock-sqlite")]
mod provider;
mod service;
mod wire;

pub use config::RuntimeSettings;
pub use service::run;
#[cfg(feature = "stock-sqlite")]
pub use service::start;
