//! Generic authorized operation contribution for North extensions.
//!
//! An extension contributes its own RAEP operation through a host-owned
//! capability. The host owns the registry, admission, authorization and
//! result delivery; the extension receives neither an administrative registry
//! handle nor a runtime supervisor. RAEP's exact operation primitives are
//! re-exported here so a contributor never duplicates protocol types.

#![warn(missing_docs)]

mod behavior;
mod contribution;
mod error;
mod registrar;

pub use behavior::{Admission, Behavior, InvocationView, RetainedCodec, RetentionSpec};
pub use contribution::{OperationContract, OperationContributor, OperationSource};
pub use error::OperationError;
pub use registrar::{OperationRegistrar, SupervisedWork};

pub use raep_ports::{
    InvocationContext, OperationHandler, OperationSpec, RuntimeError, RuntimeFuture, ScopeCheck,
};
pub use raep_types::{
    CapabilitySet, ContractVersion, ExtensionName, Idempotency, InvocationMode, InvocationOutcome,
    OperationContractId, OperationDescriptor, ResourceKind, ResourceRef, Scope, SideEffect,
    StandardScope,
};
