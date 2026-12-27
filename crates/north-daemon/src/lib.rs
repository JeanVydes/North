//! Experimental Linux host composition. The standard binary installs no operations.
#![cfg(target_os = "linux")]

mod config;
mod generation;
mod inference;
mod provider;
mod retention;
mod service;
mod wire;

pub use config::RuntimeSettings;
pub use north_extension_api::Cardinality;
pub use provider::{ProviderConfig, ProviderError};
pub use raep_http::{CookieSecurity, CookieSessionPolicy, DEFAULT_COOKIE_NAME};
pub use service::run;
pub use service::start;
pub use service::{
    CompiledComposition, CompiledExtension, run_with_cookies, run_with_journal, start_composed,
};
