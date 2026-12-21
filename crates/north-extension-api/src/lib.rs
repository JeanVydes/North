//! Canonical public contracts for native North extensions.
//!
//! This crate names extensions and services and declares the lifecycle. It
//! carries no daemon, storage, protocol or provider behavior: extensions
//! publish typed Rust services and consumers call them directly.

mod context;
mod contract;
mod directory;
mod error;
mod identity;
mod lifecycle;

pub use context::{
    CompositionAccess, ExtensionContext, ProvidedServiceRef, ResolveMode, ResolvedService,
    ScopedServiceFactory, ServiceOrigin,
};
pub use contract::{
    ApiCompatibility, Cardinality, EXTENSION_API_VERSION, ExtensionIdentity, ExtensionManifest,
    ProvidedService, RequiredService, ServiceContract, extension_api_version,
};
pub use directory::ExtensionDirectory;
pub use error::{CompositionError, ExtensionError};
pub use identity::{
    ExtensionAlias, ExtensionDescription, ExtensionId, ExtensionLicense, ExtensionName,
    InvalidIdentity, PackageName, ServiceId,
};
pub use lifecycle::{Extension, ExtensionFailure, ExtensionState};
