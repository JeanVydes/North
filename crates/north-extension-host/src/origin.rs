//! Validated Git origin identities for extension sources.

use crate::error::SourceError;
use crate::layout::sha256_hex;
use north_extension_api::PackageName;
use serde::{Deserialize, Deserializer, Serialize, de};
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use url::Url;

/// A validated repository URL for an extension source.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct RepositoryUrl(Url);

impl<'de> Deserialize<'de> for RepositoryUrl {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::new(&value).map_err(de::Error::custom)
    }
}

impl RepositoryUrl {
    /// Validates an HTTPS or absolute local-file repository URL.
    ///
    /// # Errors
    /// Returns an error when the documented preconditions are not met.
    pub fn new(value: &str) -> Result<Self, SourceError> {
        if value.is_empty()
            || value.len() > 512
            || value.starts_with('-')
            || value.chars().any(|c| {
                c.is_whitespace()
                    || c.is_control()
                    || matches!(
                        c,
                        ';' | '&' | '|' | '$' | '`' | '\\' | '"' | '\'' | '<' | '>'
                    )
            })
        {
            return Err(SourceError::InvalidUrl);
        }
        let url = Url::parse(value).map_err(|_| SourceError::InvalidUrl)?;
        let valid = match url.scheme() {
            "https" => {
                url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && url.host_str().is_some_and(|h| !h.is_empty())
            }
            "file" => {
                url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && url
                        .host_str()
                        .is_none_or(|h| h.is_empty() || h == "localhost")
                    && url.path().starts_with('/')
            }
            _ => false,
        };
        if valid {
            Ok(Self(url))
        } else {
            Err(SourceError::InvalidUrl)
        }
    }

    /// The canonical URL text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// The parsed URL.
    #[must_use]
    pub fn url(&self) -> &Url {
        &self.0
    }

    /// Filesystem path for an absolute local-file URL.
    #[must_use]
    pub fn local_path(&self) -> Option<PathBuf> {
        if self.0.scheme() == "file" {
            self.0.to_file_path().ok()
        } else {
            None
        }
    }
}

impl fmt::Display for RepositoryUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.as_str())
    }
}

impl FromStr for RepositoryUrl {
    type Err = SourceError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

/// A full lowercase 40-character Git commit revision.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct GitRevision(String);

impl<'de> Deserialize<'de> for GitRevision {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(de::Error::custom)
    }
}

impl GitRevision {
    /// Validates a full lowercase hexadecimal commit identifier.
    ///
    /// # Errors
    /// Returns an error when the documented preconditions are not met.
    pub fn new(value: impl Into<String>) -> Result<Self, SourceError> {
        let value = value.into();
        let valid = value.len() == 40
            && value
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase());
        if valid {
            Ok(Self(value))
        } else {
            Err(SourceError::InvalidRevision)
        }
    }

    /// Borrows the validated revision.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for GitRevision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for GitRevision {
    type Err = SourceError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value.to_owned())
    }
}

/// A resolved Git origin: repository, exact revision and selected package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedGitOrigin {
    repository: RepositoryUrl,
    revision: GitRevision,
    package: PackageName,
}

impl ResolvedGitOrigin {
    /// Constructs a resolved origin.
    #[must_use]
    pub fn new(repository: RepositoryUrl, revision: GitRevision, package: PackageName) -> Self {
        Self {
            repository,
            revision,
            package,
        }
    }

    /// The repository URL.
    #[must_use]
    pub fn repository(&self) -> &RepositoryUrl {
        &self.repository
    }

    /// The exact revision.
    #[must_use]
    pub fn revision(&self) -> &GitRevision {
        &self.revision
    }

    /// The selected Cargo package.
    #[must_use]
    pub fn package(&self) -> &PackageName {
        &self.package
    }

    /// Stable source-cache identity committing origin and revision.
    #[must_use]
    pub fn cache_key(&self) -> String {
        sha256_hex(format!("{}\n{}\n", self.repository, self.revision).as_bytes())
    }
}
