//! Generic authorized operation contribution for North extensions.
//!
//! An extension contributes its own RAEP operation through a host-owned
//! capability. The host owns the registry, admission, authorization and
//! result delivery; the extension receives neither an administrative registry
//! handle nor a runtime supervisor. RAEP's exact operation primitives are
//! re-exported here so a contributor never duplicates protocol types.

#![warn(missing_docs)]

pub mod artifact_access;
mod behavior;
mod contribution;
mod error;
pub mod jobs;
mod registrar;
pub mod session_binding;

pub use artifact_access::{ArtifactAccess, ArtifactAccessContract};
pub use behavior::{Admission, Behavior, InvocationView, RetainedCodec, RetentionSpec};
pub use contribution::{OperationContract, OperationContributor, OperationSource};
pub use error::OperationError;
pub use north_domain::NorthDomain;
pub use registrar::{OperationRegistrar, SupervisedWork};
pub use session_binding::{SessionAgentPolicy, SessionBinding, SessionBindingContract};

pub use raep_ports::{OperationHandler, OperationSpec, RuntimeError, RuntimeFuture};
pub use raep_types::{
    CapabilitySet, ContractVersion, ExtensionName, Idempotency, InvocationMode, InvocationOutcome,
    OperationContractId, Scope, SideEffect, StandardScope,
};

/// Resource reference specialized to `NorthDomain`.
pub type ResourceRef = raep_types::ResourceRef<north_domain::NorthResource>;
/// Resource kind specialized to `NorthDomain`.
pub type ResourceKind = raep_types::ResourceKind<north_domain::NorthResourceKind>;
/// Operation descriptor specialized to `NorthDomain`.
pub type OperationDescriptor = raep_types::OperationDescriptor<north_domain::NorthResourceKind>;
/// RAEP invocation context specialized to `NorthDomain`.
pub type InvocationContext = raep_ports::InvocationContext<north_domain::NorthResource>;
/// RAEP scope check specialized to `NorthDomain`.
pub type ScopeCheck = raep_ports::ScopeCheck<north_domain::NorthResource>;
/// RAEP operation registry specialized to `NorthDomain`.
pub type OperationRegistry = raep_server::OperationRegistry<NorthDomain>;
