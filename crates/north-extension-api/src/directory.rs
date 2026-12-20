//! The persistent directory assigned to one extension instance.

use crate::error::ExtensionError;
use std::path::{Path, PathBuf};

/// The host-prepared persistent root of one extension instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionDirectory {
    root: PathBuf,
}

impl ExtensionDirectory {
    /// Constructs a directory from an absolute host-prepared path.
    ///
    /// # Errors
    /// Returns an error when the documented preconditions are not met.
    pub fn new(root: PathBuf) -> Result<Self, ExtensionError> {
        if root.is_absolute() {
            Ok(Self { root })
        } else {
            Err(ExtensionError::message(
                "extension directory must be absolute",
            ))
        }
    }

    /// The assigned persistent root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }
}
