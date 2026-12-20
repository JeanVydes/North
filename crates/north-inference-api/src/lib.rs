//! Typed native inference and model catalog contracts for North extensions.
//!
//! North owns execution, authorization and resource control. These services
//! let an authorized extension consult installed bindings and run one
//! supervised inference without knowing the daemon, RAEP, storage or the
//! concrete HTTP provider.

pub mod binding;
pub mod catalog;
pub mod error;
pub mod inference;

pub use binding::BindingDescriptor;
pub use catalog::{ModelCatalog, ModelCatalogContract, ModelSelection};
pub use error::{InferenceError, SelectionError};
pub use inference::{InferenceContract, InferenceRequest, InferenceService};

/// Service identities reserved for the host-owned inference services.
///
/// This is the single canonical declaration: synchronization, composed
/// startup and runtime injection all reject extensions that try to publish
/// under these identities.
pub const RESERVED_SERVICES: [&str; 2] = [
    <ModelCatalogContract as north_extension_api::ServiceContract>::ID,
    <InferenceContract as north_extension_api::ServiceContract>::ID,
];
