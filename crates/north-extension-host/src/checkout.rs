//! Exact-revision managed Git checkouts for extension sources.

use crate::error::{HostError, SourceError};
use crate::origin::ResolvedGitOrigin;
use crate::process::{run_command, success_text};
use crate::source::{PackageInfo, ResolvedPackage};
use north_extension_api::PackageName;
use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

fn git_text(cache_dir: &Path, args: &[&str], label: &'static str) -> Result<String, HostError> {
    let dir = cache_dir
        .to_str()
        .ok_or(HostError::Source(SourceError::CommandFailed(label)))?;
    let mut full: Vec<&str> = vec!["-C", dir];
    full.extend_from_slice(args);
    let output = run_command("git", &full, None, 64 * 1024, Duration::from_secs(60))?;
    success_text(&output, label)
}

fn checkout_valid(origin: &ResolvedGitOrigin, cache_dir: &Path) -> bool {
    let Ok(remote) = git_text(cache_dir, &["remote", "get-url", "origin"], "remote") else {
        return false;
    };
    if remote.trim() != origin.repository().as_str() {
        return false;
    }
    let Ok(head) = git_text(cache_dir, &["rev-parse", "HEAD"], "rev-parse") else {
        return false;
    };
    if head.trim() != origin.revision().as_str() {
        return false;
    }
    let Ok(status) = git_text(cache_dir, &["status", "--porcelain"], "status") else {
        return false;
    };
    status.trim().is_empty()
}

fn clone_fresh(origin: &ResolvedGitOrigin, cache_dir: &Path) -> Result<(), HostError> {
    if let Some(parent) = cache_dir.parent() {
        std::fs::create_dir_all(parent).map_err(|_| HostError::Io)?;
    }
    if cache_dir.exists() {
        std::fs::remove_dir_all(cache_dir).map_err(|_| HostError::Io)?;
    }
    let repo = origin.repository().as_str().to_owned();
    let dest = cache_dir
        .to_str()
        .ok_or(HostError::Source(SourceError::CommandFailed("clone")))?;
    let output = run_command(
        "git",
        &["clone", "--quiet", "--no-checkout", &repo, dest],
        None,
        64 * 1024,
        Duration::from_secs(600),
    )?;
    if !output.status.success() {
        let _ = std::fs::remove_dir_all(cache_dir);
        return Err(HostError::Source(SourceError::CommandFailed("clone")));
    }
    let rev = origin.revision().as_str().to_owned();
    let checkout = git_text(cache_dir, &["checkout", "--quiet", &rev], "checkout");
    if checkout.is_err() {
        // The requested commit may not be reachable from fetched refs;
        // fetch the exact revision explicitly, then check it out.
        let dir = cache_dir
            .to_str()
            .ok_or(HostError::Source(SourceError::CommandFailed("fetch")))?;
        let fetched = run_command(
            "git",
            &["-C", dir, "fetch", "--quiet", "origin", &rev],
            None,
            64 * 1024,
            Duration::from_secs(600),
        )?;
        if !fetched.status.success() {
            return Err(HostError::Source(SourceError::CommandFailed("fetch")));
        }
        git_text(cache_dir, &["checkout", "--quiet", &rev], "checkout")?;
    }
    if checkout_valid(origin, cache_dir) {
        Ok(())
    } else {
        Err(HostError::Source(SourceError::RevisionMismatch))
    }
}
/// Ensures a checkout of the exact revision exists in the source cache.
///
/// An existing checkout is trusted only when its origin, HEAD and clean
/// status all match the requested origin; otherwise it is reconstructed.
///
/// # Errors
/// Returns a typed host error when the exact revision cannot be checked out and verified.
pub fn ensure_checkout(origin: &ResolvedGitOrigin, cache_dir: &Path) -> Result<(), HostError> {
    if cache_dir.join(".git").exists() && checkout_valid(origin, cache_dir) {
        return Ok(());
    }
    clone_fresh(origin, cache_dir)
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
    let metadata = crate::process::cargo_metadata(&manifest_path, true)?;
    let selected = select_package(&metadata, origin.package())?;
    let canonical_cache = std::fs::canonicalize(cache_dir)
        .map_err(|_| HostError::Source(SourceError::PackageNotFound))?;
    let canonical_manifest = std::fs::canonicalize(&selected.manifest_path)
        .map_err(|_| HostError::Source(SourceError::PackageNotFound))?;
    if !canonical_manifest.starts_with(&canonical_cache) {
        return Err(HostError::Source(SourceError::ManifestOutsideSource));
    }
    let package_dir = canonical_manifest
        .parent()
        .map(Path::to_path_buf)
        .ok_or(HostError::Source(SourceError::PackageNotFound))?;
    Ok(ResolvedPackage {
        package_dir,
        manifest_path: canonical_manifest,
        version: selected.version,
    })
}

fn select_package(
    metadata: &crate::source::CargoMetadata,
    package: &PackageName,
) -> Result<PackageInfo, HostError> {
    let members: BTreeSet<&str> = metadata
        .workspace_members
        .iter()
        .map(String::as_str)
        .collect();
    let mut matches: Vec<&crate::source::PackageInfo> = metadata
        .packages
        .iter()
        .filter(|candidate| {
            candidate.name == package.as_str() && members.contains(candidate.id.as_str())
        })
        .collect();
    match matches.len() {
        0 => Err(HostError::Source(SourceError::PackageNotFound)),
        1 => Ok(matches
            .pop()
            .ok_or(HostError::Source(SourceError::PackageNotFound))?
            .clone()),
        _ => Err(HostError::Source(SourceError::AmbiguousPackage)),
    }
}
