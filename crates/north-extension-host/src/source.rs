//! Validated Git source identities and bounded source resolution.

use crate::error::{HostError, SourceError};
use north_extension_api::PackageName;
use semver::Version;
use serde::Deserialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub use crate::origin::{GitRevision, RepositoryUrl, ResolvedGitOrigin};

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
    /// Exact Cargo package version.
    pub version: Version,
}

fn allowed_env() -> Vec<(&'static str, String)> {
    const KEYS: [&str; 8] = [
        "PATH",
        "HOME",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "TMPDIR",
        "USER",
        "LANG",
        "LC_ALL",
    ];
    let mut out = Vec::new();
    for key in KEYS {
        if let Ok(value) = std::env::var(key) {
            out.push((key, value));
        }
    }
    out
}

/// Runs one validated external command without a shell or ambient secrets.
///
/// # Errors
/// Returns a typed host error when the command cannot be executed.
pub fn run_command(program: &str, args: &[&str], dir: Option<&Path>) -> Result<Output, HostError> {
    let mut command = Command::new(program);
    command.args(args).env_clear();
    for (key, value) in allowed_env() {
        command.env(key, value);
    }
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    command
        .output()
        .map_err(|_| HostError::Source(SourceError::CommandFailed("spawn")))
}

fn output_text(output: &Output, label: &'static str) -> Result<String, HostError> {
    if !output.status.success() {
        return Err(HostError::Source(SourceError::CommandFailed(label)));
    }
    if output.stdout.len() > 8 * 1024 * 1024 {
        return Err(HostError::Source(SourceError::LimitExceeded));
    }
    String::from_utf8(output.stdout.clone())
        .map_err(|_| HostError::Source(SourceError::CommandFailed(label)))
}

/// Reads typed Cargo metadata for one manifest path.
///
/// # Errors
/// Returns a typed host error when Cargo metadata cannot be produced or parsed.
pub fn cargo_metadata(manifest_path: &Path) -> Result<CargoMetadata, HostError> {
    let manifest = manifest_path
        .to_str()
        .ok_or(HostError::Source(SourceError::CommandFailed("metadata")))?;
    let output = run_command(
        "cargo",
        &[
            "metadata",
            "--format-version",
            "1",
            "--manifest-path",
            manifest,
        ],
        None,
    )?;
    let text = output_text(&output, "metadata")?;
    serde_json::from_str(&text)
        .map_err(|_| HostError::Source(SourceError::CommandFailed("metadata-parse")))
}

/// Ensures a checkout of the exact revision exists in the source cache.
///
/// # Errors
/// Returns a typed host error when the exact revision cannot be checked out and verified.
pub fn ensure_checkout(origin: &ResolvedGitOrigin, cache_dir: &Path) -> Result<(), HostError> {
    let git_marker = cache_dir.join(".git");
    if !git_marker.exists() {
        if let Some(parent) = cache_dir.parent() {
            std::fs::create_dir_all(parent).map_err(|_| HostError::Io)?;
        }
        if cache_dir.exists() {
            std::fs::remove_dir_all(cache_dir).map_err(|_| HostError::Io)?;
        }
        let repo = origin.repository().as_str().to_owned();
        let dest = cache_dir
            .to_str()
            .ok_or(HostError::Source(SourceError::CommandFailed("clone")))?
            .to_owned();
        let output = run_command(
            "git",
            &["clone", "--quiet", "--no-checkout", &repo, &dest],
            None,
        )?;
        if !output.status.success() {
            let _ = std::fs::remove_dir_all(cache_dir);
            return Err(HostError::Source(SourceError::CommandFailed("clone")));
        }
    }
    let dir = cache_dir
        .to_str()
        .ok_or(HostError::Source(SourceError::CommandFailed("checkout")))?
        .to_owned();
    let rev = origin.revision().as_str().to_owned();
    let checkout = run_command("git", &["-C", &dir, "checkout", "--quiet", &rev], None)?;
    if !checkout.status.success() {
        return Err(HostError::Source(SourceError::CommandFailed("checkout")));
    }
    let head = run_command("git", &["-C", &dir, "rev-parse", "HEAD"], None)?;
    let head_text = output_text(&head, "rev-parse")?;
    if head_text.trim() != rev.as_str() {
        return Err(HostError::Source(SourceError::RevisionMismatch));
    }
    Ok(())
}

/// Resolves the selected package and its manifest path in a checkout.
///
/// # Errors
/// Returns a typed host error when the source cannot be resolved to the exact requested package.
pub fn resolve_package(
    origin: &ResolvedGitOrigin,
    cache_dir: &Path,
) -> Result<ResolvedPackage, HostError> {
    ensure_checkout(origin, cache_dir)?;
    let root_manifest = cache_dir.join("Cargo.toml");
    let manifest_path = if root_manifest.is_file() {
        root_manifest
    } else {
        // Multi-package repositories without a root workspace manifest are
        // resolved through the explicitly selected package directory.
        cache_dir.join(origin.package().as_str()).join("Cargo.toml")
    };
    let metadata = cargo_metadata(&manifest_path)?;
    select_package(&metadata, origin.package())
}

fn select_package(
    metadata: &CargoMetadata,
    package: &PackageName,
) -> Result<ResolvedPackage, HostError> {
    let members: BTreeSet<&str> = metadata
        .workspace_members
        .iter()
        .map(String::as_str)
        .collect();
    let mut fallback: Option<&PackageInfo> = None;
    for candidate in &metadata.packages {
        if candidate.name != package.as_str() {
            continue;
        }
        if members.contains(candidate.id.as_str()) {
            return Ok(ResolvedPackage {
                package_dir: candidate
                    .manifest_path
                    .parent()
                    .map(Path::to_path_buf)
                    .ok_or(HostError::Source(SourceError::PackageNotFound))?,
                manifest_path: candidate.manifest_path.clone(),
                version: candidate.version.clone(),
            });
        }
        if fallback.is_none() {
            fallback = Some(candidate);
        }
    }
    match fallback {
        Some(candidate) => Ok(ResolvedPackage {
            package_dir: candidate
                .manifest_path
                .parent()
                .map(Path::to_path_buf)
                .ok_or(HostError::Source(SourceError::PackageNotFound))?,
            manifest_path: candidate.manifest_path.clone(),
            version: candidate.version.clone(),
        }),
        None => Err(HostError::Source(SourceError::PackageNotFound)),
    }
}
