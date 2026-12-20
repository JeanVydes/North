//! Typed host errors, separated by subsystem.

use north_extension_api::{CompositionError, ExtensionId, ServiceId};
use thiserror::Error;

/// Extension configuration in the North TOML file is invalid.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// The configuration could not be read.
    #[error("extension configuration could not be read")]
    Io,
    /// The configuration exceeds its bound.
    #[error("extension configuration exceeds its size limit")]
    TooLarge,
    /// The configuration is not a valid typed document.
    #[error("extension configuration is malformed")]
    Format,
    /// A declared alias is invalid.
    #[error("invalid extension alias")]
    InvalidAlias,
    /// A declaration combines incompatible source fields.
    #[error("invalid extension declaration: {0}")]
    InvalidDeclaration(&'static str),
    /// The requested North revision is missing or invalid.
    #[error("invalid North revision selection")]
    MissingNorthRevision,
    /// A registry source was enabled; only Git sources are implemented.
    #[error("registry extension sources are not implemented")]
    UnsupportedSource,
    /// Repository or revision text is invalid.
    #[error("invalid extension source")]
    InvalidSource,
    /// A configured bound was exceeded.
    #[error("extension configuration limit exceeded")]
    LimitExceeded,
}

/// An extension manifest is missing or invalid.
#[derive(Debug, Error)]
pub enum ManifestError {
    /// The manifest could not be read.
    #[error("extension manifest could not be read")]
    Io,
    /// The manifest exceeds its bound.
    #[error("extension manifest exceeds its size limit")]
    TooLarge,
    /// The manifest is not a valid typed document.
    #[error("extension manifest is malformed")]
    Format,
    /// The manifest identity does not match the selected package.
    #[error("extension manifest identity mismatch")]
    IdentityMismatch,
    /// The manifest version differs from the Cargo package version.
    #[error("extension manifest version mismatch")]
    VersionMismatch,
    /// The extension targets an incompatible extension API.
    #[error("incompatible extension API version")]
    IncompatibleApi,
    /// A configured bound was exceeded.
    #[error("extension manifest limit exceeded")]
    LimitExceeded,
}

/// Resolving a Git source failed.
#[derive(Debug, Error)]
pub enum SourceError {
    /// The repository URL is invalid.
    #[error("invalid repository URL")]
    InvalidUrl,
    /// The revision is not a full lowercase commit identifier.
    #[error("invalid Git revision")]
    InvalidRevision,
    /// A source-control or Cargo command failed.
    #[error("source resolution command failed: {0}")]
    CommandFailed(&'static str),
    /// The checkout does not correspond to the requested revision.
    #[error("checkout does not match the requested revision")]
    RevisionMismatch,
    /// No Cargo package with the selected name exists in the source.
    #[error("selected package not found in source")]
    PackageNotFound,
    /// Several workspace packages match the selected name.
    #[error("ambiguous package in source")]
    AmbiguousPackage,
    /// The selected manifest resolves outside the managed checkout.
    #[error("package manifest escapes the managed source")]
    ManifestOutsideSource,
    /// A required manifest is not a tracked regular file at the revision.
    #[error("manifest is not tracked at the requested revision")]
    ManifestNotTracked,
    /// A source bound was exceeded.
    #[error("extension source limit exceeded")]
    LimitExceeded,
}

/// The declared dependency graph is invalid.
#[derive(Debug, Error)]
pub enum GraphError {
    /// Two enabled extensions share one canonical identity.
    #[error("duplicate enabled extension {0}")]
    DuplicateExtension(ExtensionId),
    /// A required service has no compatible enabled provider.
    #[error("missing required service {service} for {consumer}")]
    MissingDependency {
        /// The missing service.
        service: ServiceId,
        /// The requiring extension.
        consumer: ExtensionId,
    },
    /// A singleton requirement has several compatible providers.
    #[error("ambiguous providers for service {service} required by {consumer}")]
    AmbiguousService {
        /// The ambiguous service.
        service: ServiceId,
        /// The requiring extension.
        consumer: ExtensionId,
    },
    /// Providers exist but none satisfies the version requirement.
    #[error("incompatible providers for service {service} required by {consumer}")]
    IncompatibleVersion {
        /// The incompatible service.
        service: ServiceId,
        /// The requiring extension.
        consumer: ExtensionId,
    },
    /// An extension requires a service it provides itself.
    #[error("extension {0} depends on its own service {1}")]
    SelfDependency(ExtensionId, ServiceId),
    /// The dependency graph contains a cycle through this extension.
    #[error("dependency cycle involving {0}")]
    Cycle(ExtensionId),
    /// A configured bound was exceeded.
    #[error("extension graph limit exceeded")]
    LimitExceeded,
    /// An extension declared a service identity reserved for the host.
    #[error("extension declares host-reserved service {0}")]
    ReservedService(ServiceId),
}

/// The extension lockfile is missing or invalid.
#[derive(Debug, Error)]
pub enum LockError {
    /// The lockfile could not be read or written.
    #[error("extension lockfile I/O failed")]
    Io,
    /// The lockfile exceeds its bound.
    #[error("extension lockfile exceeds its size limit")]
    TooLarge,
    /// The lockfile is not a valid typed document.
    #[error("extension lockfile is malformed")]
    Format,
    /// The lockfile format version is not supported.
    #[error("unsupported extension lockfile format")]
    UnsupportedVersion,
    /// No lockfile exists for this instance.
    #[error("extension lockfile is missing; synchronize extensions first")]
    Missing,
    /// A digest field is not a valid lowercase hex digest.
    #[error("extension lockfile contains an invalid digest")]
    InvalidDigest,
    /// The lockfile targets an incompatible extension API.
    #[error("extension lockfile targets an incompatible extension API")]
    IncompatibleApi,
}

/// Building the generated composed host failed.
#[derive(Debug, Error)]
pub enum BuildError {
    /// The generated project could not be written or serialized.
    #[error("generated composition could not be prepared")]
    Generation,
    /// Cargo resolution or compilation failed.
    #[error("composed host build failed: {0}")]
    CargoFailed(&'static str),
    /// A canonical crate appears under more than one source identity.
    #[error("dependency identity conflict for {0}")]
    IdentityConflict(String),
    /// A build bound was exceeded.
    #[error("composed host build limit exceeded")]
    LimitExceeded,
}

/// A composed-host artifact is unavailable or does not verify.
#[derive(Debug, Error)]
pub enum ArtifactError {
    /// No verified artifact exists for the enabled declarations.
    #[error("composed host artifact is unavailable; synchronize extensions")]
    Missing,
    /// The artifact digest does not match the lockfile.
    #[error("composed host artifact integrity mismatch")]
    DigestMismatch,
    /// Enabled declarations differ from the locked composition.
    #[error("composed host composition is stale; synchronize extensions")]
    StaleDeclarations,
    /// The embedded composition differs from the lockfile.
    #[error("composed host composition mismatch")]
    CompositionMismatch,
    /// The launcher artifact format is incompatible.
    #[error("incompatible launcher artifact format {0}")]
    IncompatibleLauncherFormat(u32),
}

/// Any extension-host failure.
#[derive(Debug, Error)]
pub enum HostError {
    /// Configuration failed.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// Manifest validation failed.
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    /// Source resolution failed.
    #[error(transparent)]
    Source(#[from] SourceError),
    /// Dependency graph validation failed.
    #[error(transparent)]
    Graph(#[from] GraphError),
    /// Lockfile handling failed.
    #[error(transparent)]
    Lock(#[from] LockError),
    /// Composed-host building failed.
    #[error(transparent)]
    Build(#[from] BuildError),
    /// Artifact verification failed.
    #[error(transparent)]
    Artifact(#[from] ArtifactError),
    /// Composition rules rejected initialization.
    #[error(transparent)]
    Composition(#[from] CompositionError),
    /// One extension failed to initialize; prior instances were stopped.
    #[error("extension {extension} failed to initialize: {message}")]
    Initialization {
        /// The extension that failed.
        extension: ExtensionId,
        /// Bounded failure text.
        message: String,
    },
    /// One extension failed to shut down.
    #[error("extension {extension} failed to shut down: {message}")]
    Shutdown {
        /// The extension that failed.
        extension: ExtensionId,
        /// Bounded failure text.
        message: String,
    },
    /// Another synchronization holds the instance lock.
    #[error("another extension synchronization is in progress")]
    SyncInProgress,
    /// General host I/O failed.
    #[error("extension host I/O failed")]
    Io,
}
