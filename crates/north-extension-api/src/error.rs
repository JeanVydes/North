//! Typed composition and extension failure errors.

use crate::identity::ServiceId;
use thiserror::Error;

/// A declared service-dependency rule could not be satisfied as written.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CompositionError {
    /// The service was not declared in the consumer manifest.
    #[error("undeclared dependency access for service {0}")]
    UndeclaredDependency(ServiceId),
    /// The service was not declared in the provider manifest.
    #[error("undeclared service publication for service {0}")]
    UndeclaredPublication(ServiceId),
    /// The same service was published twice by one extension instance.
    #[error("duplicate publication of service {0}")]
    DuplicatePublication(ServiceId),
    /// A declared provided service was never published.
    #[error("declared service {0} was not published")]
    MissingPublication(ServiceId),
    /// No compatible enabled provider exists.
    #[error("missing required service {0}")]
    MissingService(ServiceId),
    /// More than one compatible provider exists for a singleton access.
    #[error("ambiguous providers for service {0}")]
    AmbiguousService(ServiceId),
    /// Providers exist but none satisfies the declared version requirement.
    #[error("incompatible providers for service {0}")]
    IncompatibleVersion(ServiceId),
    /// The declared cardinality does not permit this access shape.
    #[error("cardinality does not permit this access for service {0}")]
    CardinalityMisuse(ServiceId),
    /// The Rust contract type does not match the published service type.
    #[error("contract type mismatch for service {0}")]
    ContractTypeMismatch(ServiceId),
    /// A contract identifier constant is not a valid service identity.
    #[error("invalid contract identifier")]
    InvalidContractId,
    /// A host-owned service has no extension origin to report.
    #[error("host-owned service {0} has no extension origin")]
    HostServiceWithoutExtensionOrigin(ServiceId),
    /// An extension tried to publish an identity reserved for the host.
    #[error("service {0} is reserved for the host")]
    ReservedService(ServiceId),
}

/// An extension lifecycle failure.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ExtensionError {
    /// A composition rule rejected the initialization.
    #[error(transparent)]
    Composition(#[from] CompositionError),
    /// The extension reported its own failure with bounded text.
    #[error("extension failed: {0}")]
    Failed(String),
}

impl ExtensionError {
    /// Builds a bounded failure from extension-owned text, discarding text
    /// that cannot satisfy the bound instead of truncating meaning silently.
    pub fn message(text: impl Into<String>) -> Self {
        let text = text.into();
        if text.is_empty() || text.len() > 512 || text.chars().any(char::is_control) {
            return Self::Failed("extension failed".to_owned());
        }
        Self::Failed(text)
    }
}
