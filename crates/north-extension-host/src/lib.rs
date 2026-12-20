//! Native extension composition host for North.
//!
//! The host decodes declarative Git extension sources, validates their
//! dependency graph, builds one generated composed executable and owns the
//! extension registry lifecycle. It never interprets extension behavior.

pub(crate) mod access;
pub mod artifact;
pub mod build;
mod checkout;
pub mod commands;
pub mod config;
pub mod error;
pub mod graph;
pub mod host_services;
mod identity;
pub mod launcher;
pub mod layout;
pub mod locked;
pub mod lockfile;
pub mod locking;
pub mod manifest;
pub mod origin;
mod process;
pub mod registry;
mod registry_lifecycle;
pub(crate) mod render;
pub mod report;
pub mod source;

pub use commands::{SyncOptions, SyncOutcome, sync};
pub use error::HostError;
pub use host_services::{
    HostServiceDeclaration, HostServiceSet, HostServiceSource, NoHostServices,
};
pub use launcher::{
    ActiveComposition, LauncherDecision, artifact_for, validate_active, validate_active_composed,
    verify_embedded,
};
pub use layout::InstanceRoot;
pub use lockfile::{
    ArtifactDigest, CargoLockDigest, CompositionDigest, DeclarationDigest, ExtensionLock,
    LockedArtifact, LockedExtension, ManifestDigest,
};
pub use locking::SyncLock;
pub use registry::{Registration, RunningExtensions, initialize_all};
pub use report::{
    GraphEdge, ListEntry, ListState, canonical_north_source, graph, list, render_graph, render_list,
};
pub use source::{GitRevision, RepositoryUrl, ResolvedGitOrigin};
