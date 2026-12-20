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
        // A clean status still permits ignored leftovers; the managed cache
        // must contain exactly the revision so no substituted file can
        // influence Cargo's manifest reading.
        git_text(cache_dir, &["clean", "-ffdxq"], "clean")?;
        return Ok(());
    }
    clone_fresh(origin, cache_dir)
}

/// Requires the working-tree manifest to be byte-identical to its committed
/// blob at the validated revision.
fn working_matches_blob(path: &Path, committed: &[u8]) -> Result<(), HostError> {
    let working = crate::layout::read_bounded(path, crate::layout::MANIFEST_LIMIT)
        .map_err(|_| HostError::Source(SourceError::ManifestNotTracked))?;
    if working == committed {
        Ok(())
    } else {
        Err(HostError::Source(SourceError::ManifestNotTracked))
    }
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
    let canonical_cache = std::fs::canonicalize(cache_dir)
        .map_err(|_| HostError::Source(SourceError::PackageNotFound))?;
    let revision = origin.revision().as_str();
    let root_manifest = canonical_cache.join("Cargo.toml");
    let manifest_path = if root_manifest.is_file() {
        root_manifest
    } else {
        // Multi-package repositories without a root workspace manifest are
        // resolved through the explicitly selected package directory.
        canonical_cache
            .join(origin.package().as_str())
            .join("Cargo.toml")
    };
    let relative = manifest_path
        .strip_prefix(&canonical_cache)
        .map_err(|_| HostError::Source(SourceError::ManifestOutsideSource))?;
    // Both manifests must be tracked regular files at the exact revision
    // before their contents can influence selection.
    let committed = tracked_regular_file(cache_dir, revision, relative)?;
    working_matches_blob(&manifest_path, &committed)?;
    let metadata = crate::process::cargo_metadata(&manifest_path, true)?;
    let selected = select_package(&metadata, origin.package())?;
    let canonical_manifest = std::fs::canonicalize(&selected.manifest_path)
        .map_err(|_| HostError::Source(SourceError::PackageNotFound))?;
    if !canonical_manifest.starts_with(&canonical_cache) {
        return Err(HostError::Source(SourceError::ManifestOutsideSource));
    }
    let package_dir = canonical_manifest
        .parent()
        .map(Path::to_path_buf)
        .ok_or(HostError::Source(SourceError::PackageNotFound))?;
    let cargo_relative = canonical_manifest
        .strip_prefix(&canonical_cache)
        .map_err(|_| HostError::Source(SourceError::ManifestOutsideSource))?;
    let committed_cargo = tracked_regular_file(cache_dir, revision, cargo_relative)?;
    working_matches_blob(&canonical_manifest, &committed_cargo)?;
    let extension_relative = package_dir
        .strip_prefix(&canonical_cache)
        .map_err(|_| HostError::Source(SourceError::ManifestOutsideSource))?
        .join("extension.toml");
    let extension_manifest = tracked_regular_file(cache_dir, revision, &extension_relative)?;
    Ok(ResolvedPackage {
        package_dir,
        manifest_path: canonical_manifest,
        extension_manifest,
        version: selected.version,
    })
}

/// Reads one path as a tracked regular file at the exact revision.
///
/// The Git object database is the only source: an ignored, untracked or
/// locally substituted working-tree file can never participate.
fn tracked_regular_file(
    cache_dir: &Path,
    revision: &str,
    relative: &Path,
) -> Result<Vec<u8>, HostError> {
    let relative_text = relative
        .to_str()
        .ok_or(HostError::Source(SourceError::ManifestNotTracked))?;
    let tree = git_text(
        cache_dir,
        &["ls-tree", "-z", revision, "--", relative_text],
        "ls-tree",
    )?;
    let entry = tree.trim_end_matches('\0');
    if entry.is_empty() || entry.contains('\0') {
        return Err(HostError::Source(SourceError::ManifestNotTracked));
    }
    let (meta, listed) = entry
        .split_once('\t')
        .ok_or(HostError::Source(SourceError::ManifestNotTracked))?;
    let mut fields = meta.split(' ');
    let (Some(mode), Some(kind), Some(object), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return Err(HostError::Source(SourceError::ManifestNotTracked));
    };
    if kind != "blob" || !matches!(mode, "100644" | "100755") || listed != relative_text {
        return Err(HostError::Source(SourceError::ManifestNotTracked));
    }
    let contents = git_text(cache_dir, &["cat-file", "blob", object], "cat-file")
        .map_err(|_| HostError::Source(SourceError::ManifestNotTracked))?;
    Ok(contents.into_bytes())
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
