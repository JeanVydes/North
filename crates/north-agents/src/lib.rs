//! Standard North agent definitions, registry and consumer-scoped resolution.
//!
//! Agents are declarative behavior definitions owned by North, not an
//! installable extension. Definitions are inert data; resolution uses the
//! consumer's own authorized model catalog and authenticated tool snapshot.
//! Execution and authority remain with the host supervisor and the agent
//! loop behavior.
//!
//! The `native` feature (default) adds the official TOML configuration
//! loader for an operator-owned agent directory. With `--no-default-features`
//! only the contracts and resolution domain remain.

mod contract;
mod definition;
mod error;
mod identity;
mod instructions;
mod registry;
mod resolution;
mod resolved;

#[cfg(feature = "native")]
mod config;

pub use contract::AgentsContract;
pub use definition::AgentDefinition;
pub use error::{AgentResolutionError, InvalidAgentValue};
pub use identity::{AgentDescription, AgentId, AgentName};
pub use instructions::Instructions;
pub use registry::AgentRegistry;
pub use resolved::ResolvedAgent;

#[cfg(feature = "native")]
pub use config::{empty_registry, load_registry};
#[cfg(feature = "native")]
pub use error::AgentConfigError;
