//! The host capability an extension requires to contribute one operation.

use crate::{OperationError, OperationRegistrar};
use north_extension_api::ServiceContract;
use raep_ports::ScopeCheck;
use std::sync::Arc;

/// One extension-owned RAEP operation contributed to the host.
///
/// The source registers its operation through the host-authorized registrar
/// and states the exact scope checks it is willing to serve. Registration
/// alone grants nothing: the host asks [`OperationSource::authorize`] for
/// every invocation and independently enforces its own grants.
pub trait OperationSource: Send + Sync {
    /// Registers the operation through the host-authorized registrar.
    ///
    /// # Errors
    /// Returns a typed error when the declaration is rejected.
    fn register(&self, registrar: &mut OperationRegistrar<'_>) -> Result<(), OperationError>;

    /// Whether the host may admit this exact scope check for the source.
    fn authorize(&self, check: &ScopeCheck) -> bool;
}

/// Host-owned capability for contributing operations.
///
/// A contributor is available only while the host is starting. After the
/// registry is finalized every contribution is rejected.
pub trait OperationContributor: Send + Sync {
    /// Contributes one source to the running host.
    ///
    /// # Errors
    /// Returns a typed error when the capability is closed, the source is
    /// rejected, or its operation declaration is invalid.
    fn contribute(&self, source: Arc<dyn OperationSource>) -> Result<(), OperationError>;
}

/// The host service identity extensions require.
pub struct OperationContract;

impl ServiceContract for OperationContract {
    type Service = dyn OperationContributor;

    const ID: &'static str = "north.operations.contribute";
    const VERSION: &'static str = "0.1.0";
}
