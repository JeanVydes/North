//! Immutable content-addressed composed-host artifact publication.

use crate::error::{ArtifactError, HostError};
use crate::layout::{InstanceRoot, ensure_regular_file, sha256_file};
use crate::locked::{ArtifactDigest, CargoLockDigest, CompositionDigest};
use std::path::{Path, PathBuf};

/// Largest composed-host artifact accepted for digest verification.
pub const ARTIFACT_LIMIT: u64 = 512 * 1024 * 1024;
/// Largest retained Cargo.lock accepted for digest verification.
pub const CARGO_LOCK_LIMIT: u64 = 8 * 1024 * 1024;

/// One published immutable artifact.
#[derive(Clone, Debug)]
pub struct PublishedArtifact {
    /// Absolute executable path.
    pub path: PathBuf,
    /// Exact executable digest.
    pub digest: ArtifactDigest,
    /// Generated Cargo.lock digest.
    pub cargo_lock_digest: CargoLockDigest,
}

/// Derives the executable path from validated composition and artifact digests.
#[must_use]
pub fn path_for(
    root: &InstanceRoot,
    composition: &CompositionDigest,
    digest: &ArtifactDigest,
) -> PathBuf {
    root.builds()
        .join(composition.as_str())
        .join(digest.as_str())
        .join("north-composed-host")
}

/// Derives the retained Cargo.lock path for one artifact.
#[must_use]
pub fn cargo_lock_path_for(
    root: &InstanceRoot,
    composition: &CompositionDigest,
    digest: &ArtifactDigest,
) -> PathBuf {
    root.builds()
        .join(composition.as_str())
        .join(digest.as_str())
        .join("Cargo.lock")
}

fn sync_dir(dir: &Path) {
    if let Ok(handle) = std::fs::File::open(dir) {
        let _ = handle.sync_all();
    }
}

/// Publishes an executable and its Cargo.lock at their immutable address.
///
/// Existing different bytes at the destination are never overwritten.
///
/// # Errors
/// Returns a typed host error when publication or verification fails.
pub fn publish(
    root: &InstanceRoot,
    executable: &Path,
    cargo_lock: &Path,
    composition: &CompositionDigest,
) -> Result<PublishedArtifact, HostError> {
    let digest = ArtifactDigest::from_digest_hex(sha256_file(executable, ARTIFACT_LIMIT)?);
    let cargo_lock_digest =
        CargoLockDigest::from_digest_hex(sha256_file(cargo_lock, CARGO_LOCK_LIMIT)?);
    let final_path = path_for(root, composition, &digest);
    let lock_path = cargo_lock_path_for(root, composition, &digest);
    let final_dir = final_path
        .parent()
        .ok_or(HostError::Artifact(ArtifactError::Missing))?;
    crate::layout::create_private_dir(final_dir)?;
    if final_path.exists() {
        if ensure_regular_file(&final_path).is_err()
            || sha256_file(&final_path, ARTIFACT_LIMIT)? != digest.as_str()
        {
            return Err(HostError::Artifact(ArtifactError::DigestMismatch));
        }
    } else {
        publish_executable(root, executable, &final_path, &digest)?;
    }
    if lock_path.exists() {
        if ensure_regular_file(&lock_path).is_err()
            || sha256_file(&lock_path, CARGO_LOCK_LIMIT)? != cargo_lock_digest.as_str()
        {
            return Err(HostError::Artifact(ArtifactError::DigestMismatch));
        }
    } else {
        let bytes = crate::layout::read_bounded(cargo_lock, CARGO_LOCK_LIMIT)?;
        crate::layout::write_atomic(&lock_path, &bytes)?;
        sync_dir(final_dir);
    }
    verify(&final_path, &digest)?;
    verify_cargo_lock_file(&lock_path, &cargo_lock_digest)?;
    Ok(PublishedArtifact {
        path: final_path,
        digest,
        cargo_lock_digest,
    })
}

fn publish_executable(
    root: &InstanceRoot,
    executable: &Path,
    final_path: &Path,
    digest: &ArtifactDigest,
) -> Result<(), HostError> {
    let staging = root.staging().join(format!(
        "artifact-{}-{}",
        digest.as_str(),
        std::process::id()
    ));
    crate::layout::create_private_dir(&staging)?;
    let staged = staging.join("north-composed-host");
    let copied = copy_exclusive(executable, &staged);
    if copied.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
        return copied;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))
            .map_err(|_| HostError::Io)?;
    }
    let verified = sha256_file(&staged, ARTIFACT_LIMIT);
    if !matches!(&verified, Ok(text) if text == digest.as_str()) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(HostError::Artifact(ArtifactError::DigestMismatch));
    }
    if let Ok(file) = std::fs::File::open(&staged) {
        let _ = file.sync_all();
    }
    std::fs::rename(&staged, final_path).map_err(|_| HostError::Io)?;
    if let Some(parent) = final_path.parent() {
        sync_dir(parent);
    }
    let _ = std::fs::remove_dir_all(&staging);
    Ok(())
}

fn copy_exclusive(source: &Path, dest: &Path) -> Result<(), HostError> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut input = std::fs::File::open(source).map_err(|_| HostError::Io)?;
    let mut file = options.open(dest).map_err(|_| HostError::Io)?;
    std::io::copy(&mut input, &mut file).map_err(|_| HostError::Io)?;
    file.sync_all().map_err(|_| HostError::Io)
}

/// Verifies one artifact file against its locked digest.
///
/// # Errors
/// Returns a typed host error when the artifact is missing or does not verify.
pub fn verify(path: &Path, expected: &ArtifactDigest) -> Result<(), HostError> {
    if !path.exists() {
        return Err(HostError::Artifact(ArtifactError::Missing));
    }
    if ensure_regular_file(path).is_err() {
        return Err(HostError::Artifact(ArtifactError::DigestMismatch));
    }
    if sha256_file(path, ARTIFACT_LIMIT)? == expected.as_str() {
        Ok(())
    } else {
        Err(HostError::Artifact(ArtifactError::DigestMismatch))
    }
}

fn verify_cargo_lock_file(path: &Path, expected: &CargoLockDigest) -> Result<(), HostError> {
    if ensure_regular_file(path).is_err() {
        return Err(HostError::Artifact(ArtifactError::DigestMismatch));
    }
    if sha256_file(path, CARGO_LOCK_LIMIT)? == expected.as_str() {
        Ok(())
    } else {
        Err(HostError::Artifact(ArtifactError::DigestMismatch))
    }
}

/// Verifies the retained Cargo.lock recorded for one artifact.
///
/// # Errors
/// Returns a typed host error when the retained lock is missing or mismatched.
pub fn verify_cargo_lock(
    root: &InstanceRoot,
    composition: &CompositionDigest,
    digest: &ArtifactDigest,
    expected: &CargoLockDigest,
) -> Result<(), HostError> {
    let path = cargo_lock_path_for(root, composition, digest);
    if !path.exists() {
        return Err(HostError::Artifact(ArtifactError::Missing));
    }
    verify_cargo_lock_file(&path, expected)
}
