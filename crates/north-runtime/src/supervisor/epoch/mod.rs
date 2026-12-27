//! Automatic monotonic admission generation coordination.

mod coordinator;
mod policy;
mod reclaim;
mod state;

pub(crate) use coordinator::GenerationCoordinator;
pub use policy::GenerationPolicy;
