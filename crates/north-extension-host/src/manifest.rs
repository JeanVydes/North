//! The `extension.toml` manifest boundary.

use crate::error::{HostError, ManifestError};
use north_extension_api::{
    ApiCompatibility, Cardinality, ExtensionDescription, ExtensionId, ExtensionIdentity,
    ExtensionLicense, ExtensionManifest, ExtensionName, ProvidedService, RequiredService,
    ServiceId, extension_api_version,
};
use semver::{Version, VersionReq};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;
use std::str::FromStr;

/// Maximum provided services declared by one extension.
pub const MAX_PROVIDED: usize = 128;
/// Maximum required services declared by one extension.
pub const MAX_REQUIRED: usize = 128;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    extension: RawIdentity,
    compatibility: RawCompatibility,
    #[serde(default)]
    provides: BTreeMap<String, RawProvided>,
    #[serde(default)]
    requires: BTreeMap<String, RawRequired>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawIdentity {
    id: String,
    name: String,
    version: Version,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    repository: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCompatibility {
    extension_api: Version,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProvided {
    version: Version,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRequired {
    version: VersionReq,
    cardinality: Cardinality,
}

/// Loads and validates the manifest adjacent to a package manifest.
///
/// # Errors
/// Returns a typed error when the document cannot be read, exceeds its bound, or fails validation.
pub fn load(manifest_path: &Path) -> Result<ExtensionManifest, HostError> {
    let metadata =
        std::fs::metadata(manifest_path).map_err(|_| HostError::Manifest(ManifestError::Io))?;
    if metadata.len() > crate::layout::MANIFEST_LIMIT {
        return Err(HostError::Manifest(ManifestError::TooLarge));
    }
    let bytes = crate::layout::read_bounded(manifest_path, crate::layout::MANIFEST_LIMIT)
        .map_err(|_| HostError::Manifest(ManifestError::Io))?;
    parse(&bytes)
}

/// Parses and validates manifest bytes.
///
/// # Errors
/// Returns a typed error when the document is malformed or violates a validation rule.
pub fn parse(bytes: &[u8]) -> Result<ExtensionManifest, HostError> {
    let raw: RawManifest =
        toml::from_slice(bytes).map_err(|_| HostError::Manifest(ManifestError::Format))?;
    if raw.provides.len() > MAX_PROVIDED || raw.requires.len() > MAX_REQUIRED {
        return Err(HostError::Manifest(ManifestError::LimitExceeded));
    }
    let identity = convert_identity(raw.extension)?;
    let mut provides = BTreeMap::new();
    for (text, provided) in raw.provides {
        let id =
            ServiceId::from_str(&text).map_err(|_| HostError::Manifest(ManifestError::Format))?;
        provides.insert(id, ProvidedService::new(provided.version));
    }
    let mut requires = BTreeMap::new();
    for (text, required) in raw.requires {
        let id =
            ServiceId::from_str(&text).map_err(|_| HostError::Manifest(ManifestError::Format))?;
        requires.insert(
            id,
            RequiredService::new(required.version, required.cardinality),
        );
    }
    let manifest = ExtensionManifest::new(
        identity,
        ApiCompatibility::new(raw.compatibility.extension_api),
        provides,
        requires,
    );
    if !is_api_compatible(&manifest) {
        return Err(HostError::Manifest(ManifestError::IncompatibleApi));
    }
    Ok(manifest)
}

/// Whether the manifest targets this host's extension API generation.
#[must_use]
pub fn is_api_compatible(manifest: &ExtensionManifest) -> bool {
    let current = extension_api_version();
    let requirement = format!("^{current}");
    VersionReq::parse(&requirement)
        .is_ok_and(|req| req.matches(manifest.compatibility().extension_api()))
}

fn convert_identity(raw: RawIdentity) -> Result<ExtensionIdentity, HostError> {
    let id =
        ExtensionId::from_str(&raw.id).map_err(|_| HostError::Manifest(ManifestError::Format))?;
    let name = ExtensionName::from_str(&raw.name)
        .map_err(|_| HostError::Manifest(ManifestError::Format))?;
    let description = match &raw.description {
        Some(text) => Some(
            ExtensionDescription::from_str(text)
                .map_err(|_| HostError::Manifest(ManifestError::Format))?,
        ),
        None => None,
    };
    let license = match &raw.license {
        Some(text) => Some(
            ExtensionLicense::from_str(text)
                .map_err(|_| HostError::Manifest(ManifestError::Format))?,
        ),
        None => None,
    };
    if let Some(repository) = &raw.repository
        && (repository.is_empty()
            || repository.len() > 512
            || repository
                .chars()
                .any(|c| c.is_whitespace() || c.is_control()))
    {
        return Err(HostError::Manifest(ManifestError::Format));
    }
    Ok(ExtensionIdentity::new(
        id,
        name,
        raw.version,
        description,
        license,
        raw.repository,
    ))
}
