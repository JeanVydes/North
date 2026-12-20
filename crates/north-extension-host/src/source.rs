//! Validated Git source identities and bounded source resolution.

use semver::Version;
use serde::Deserialize;
use std::path::PathBuf;

pub use crate::checkout::{ensure_checkout, resolve_package};
pub use crate::origin::{GitRevision, RepositoryUrl, ResolvedGitOrigin};
pub use crate::process::{CommandOutput, cargo_metadata, run_command};

/// One package reported by Cargo metadata at the typed boundary.
#[derive(Clone, Debug, Deserialize)]
pub struct PackageInfo {
    /// Cargo package name.
    pub name: String,
    /// Exact package version.
    pub version: Version,
    /// Cargo package identifier.
    pub id: String,
    /// Absolute manifest path.
    pub manifest_path: PathBuf,
    /// Package source identity, absent for path members.
    #[serde(default)]
    pub source: Option<String>,
}

/// Typed Cargo metadata for one manifest.
#[derive(Clone, Debug, Deserialize)]
pub struct CargoMetadata {
    /// All packages in the resolved graph fragment.
    pub packages: Vec<PackageInfo>,
    /// Workspace member package identifiers.
    #[serde(default)]
    pub workspace_members: Vec<String>,
}

/// A selected package inside a resolved checkout.
#[derive(Clone, Debug)]
pub struct ResolvedPackage {
    /// Directory containing the package manifest.
    pub package_dir: PathBuf,
    /// Package manifest path.
    pub manifest_path: PathBuf,
    /// `extension.toml` contents read from the exact requested revision.
    pub extension_manifest: Vec<u8>,
    /// Exact Cargo package version.
    pub version: Version,
}
