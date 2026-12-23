//! Typed native inference and model catalog contracts for North extensions.
//!
//! North owns execution, authorization and resource control. These services
//! let an authorized extension consult installed bindings and run one
//! supervised inference without knowing the daemon, RAEP, storage or the
//! concrete HTTP provider.

pub mod binding;
pub mod catalog;
pub mod continuity;
pub mod error;
pub mod inference;
pub mod stream;

pub use binding::BindingDescriptor;
pub use catalog::{ModelCatalog, ModelCatalogContract, ModelSelection};
pub use continuity::{
    ContinuityLimits, ContinuityProof, EvidenceError, InferenceResult, MessageProof,
};
pub use error::{InferenceError, SelectionError};
pub use inference::{InferenceContract, InferenceRequest, InferenceService};
pub use north_runtime::ExecutionId;
pub use stream::{InferenceFailure, InferenceStream};

/// One host-owned service declaration: identity and semantic version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostService {
    /// Canonical service identity.
    pub id: &'static str,
    /// Semantic contract version.
    pub version: &'static str,
}

/// Services owned by the host.
///
/// This is the single canonical declaration: synchronization, composed
/// startup, graph compatibility and runtime injection all derive from it.
pub const HOST_SERVICES: [HostService; 2] = [
    HostService {
        id: <ModelCatalogContract as north_extension_api::ServiceContract>::ID,
        version: <ModelCatalogContract as north_extension_api::ServiceContract>::VERSION,
    },
    HostService {
        id: <InferenceContract as north_extension_api::ServiceContract>::ID,
        version: <InferenceContract as north_extension_api::ServiceContract>::VERSION,
    },
];
