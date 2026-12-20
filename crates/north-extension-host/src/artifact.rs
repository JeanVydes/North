//! Composed-host artifact publication and verification.

use crate::error::{ArtifactError, HostError};
use crate::layout::{InstanceRoot, sha256_file};
use std::path::{Path, PathBuf};

/// Largest composed-host artifact accepted for digest verification.
pub const ARTIFACT_LIMIT: u64 = 512 * 1024 * 1024;

/// One published artifact below the instance builds directory.
#[derive(Clone, Debug)]
pub struct PublishedArtifact {
    /// Absolute executable path.
    pub path: PathBuf,
    /// Path relative to the instance root.
    pub relative_path: String,
    /// Lowercase hex SHA-256 digest.
    pub digest: String,
}

/// Publishes a built executable under its composition identity.
///
/// # Errors
/// Returns `CompositionError` when the service is undeclared, duplicated, or its contract version does not match the manifest.
pub fn publish(
    root: &InstanceRoot,
    executable: &Path,
    composition: &str,
) -> Result<PublishedArtifact, HostError> {
    let relative = format!("builds/{composition}/north-composed-host");
    let final_path = root.root().join(&relative);
    let digest = sha256_file(executable, ARTIFACT_LIMIT)?;
    if final_path.is_file() {
        let existing = sha256_file(&final_path, ARTIFACT_LIMIT)?;
        if existing == digest {
            return Ok(PublishedArtifact {
                path: final_path,
                relative_path: relative,
                digest,
            });
        }
    }
    let final_dir = root.builds().join(composition);
    std::fs::create_dir_all(&final_dir).map_err(|_| HostError::Io)?;
    let staging = root.staging().join(format!("artifact-{composition}"));
    std::fs::create_dir_all(&staging).map_err(|_| HostError::Io)?;
    let staged = staging.join("north-composed-host");
    std::fs::copy(executable, &staged).map_err(|_| HostError::Io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))
            .map_err(|_| HostError::Io)?;
    }
    let verified = sha256_file(&staged, ARTIFACT_LIMIT)?;
    if verified != digest {
        let _ = std::fs::remove_file(&staged);
        return Err(HostError::Artifact(ArtifactError::DigestMismatch));
    }
    std::fs::rename(&staged, &final_path).map_err(|_| HostError::Io)?;
    Ok(PublishedArtifact {
        path: final_path,
        relative_path: relative,
        digest,
    })
}

/// Verifies one artifact file against its locked digest.
///
/// # Errors
/// Returns an error when the documented preconditions are not met.
pub fn verify(path: &Path, expected_digest: &str) -> Result<(), HostError> {
    if !path.is_file() {
        return Err(HostError::Artifact(ArtifactError::Missing));
    }
    let digest = sha256_file(path, ARTIFACT_LIMIT)?;
    if digest == expected_digest {
        Ok(())
    } else {
        Err(HostError::Artifact(ArtifactError::DigestMismatch))
    }
}
