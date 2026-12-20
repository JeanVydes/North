//! Native extension composition host for North.
//!
//! The host decodes declarative Git extension sources, validates their
//! dependency graph, builds one generated composed executable and owns the
//! extension registry lifecycle. It never interprets extension behavior.

pub(crate) mod access;
pub mod artifact;
pub mod build;
pub mod commands;
pub mod config;
pub mod error;
pub mod graph;
pub mod launcher;
pub mod layout;
pub mod locked;
pub mod lockfile;
pub mod manifest;
pub mod origin;
pub mod registry;
pub(crate) mod render;
pub mod report;
pub mod source;

pub use commands::{SyncOptions, SyncOutcome, sync};
pub use error::HostError;
pub use launcher::{LauncherDecision, artifact_for, verify_embedded};
pub use layout::InstanceRoot;
pub use registry::{Registration, RunningExtensions, initialize_all};
pub use report::{
    GraphEdge, ListEntry, canonical_north_source, graph, list, render_graph, render_list,
};
pub use source::{GitRevision, RepositoryUrl, ResolvedGitOrigin};
