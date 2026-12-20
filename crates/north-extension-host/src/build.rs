//! Generated composed-host project construction and compilation.

use crate::error::{BuildError, HostError};
use crate::graph::{SourceIdentity, validate_canonical_identities};
use crate::layout::GENERATED_LIMIT;
use crate::source::{ResolvedGitOrigin, cargo_metadata};
use north_extension_api::ExtensionManifest;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// Cargo profile used for the composed host artifact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildProfile {
    /// Debug profile for local verification.
    Dev,
    /// Release profile for published artifacts.
    Release,
}

impl BuildProfile {
    /// Profile argument accepted by `cargo build --profile`.
    #[must_use]
    pub fn cargo_arg(self) -> &'static str {
        match self {
            Self::Dev => "dev",
            Self::Release => "release",
        }
    }

    /// Directory name Cargo uses below `target` for this profile.
    #[must_use]
    pub fn directory(self) -> &'static str {
        match self {
            Self::Dev => "debug",
            Self::Release => "release",
        }
    }
}

impl fmt::Display for BuildProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Dev => "dev",
            Self::Release => "release",
        })
    }
}

impl FromStr for BuildProfile {
    type Err = BuildError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "dev" => Ok(Self::Dev),
            "release" => Ok(Self::Release),
            _ => Err(BuildError::Generation),
        }
    }
}

/// The effective compiler identity captured during a build.
///
/// # Errors
/// Returns a typed host error when the compiler identity cannot be captured.
pub fn compiler_identity() -> Result<String, HostError> {
    let output = crate::source::run_command(
        "rustc",
        &["-vV"],
        None,
        64 * 1024,
        std::time::Duration::from_secs(30),
    )?;
    if !output.status.success() || output.truncated {
        return Err(HostError::Build(BuildError::CargoFailed("rustc-version")));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|_| HostError::Build(BuildError::CargoFailed("rustc-version")))?;
    let identity = text.trim().to_owned();
    if identity.is_empty() {
        return Err(HostError::Build(BuildError::CargoFailed("rustc-version")));
    }
    Ok(identity)
}

#[derive(Serialize)]
struct GeneratedManifest {
    package: GeneratedPackage,
    workspace: GeneratedWorkspace,
    dependencies: BTreeMap<String, GeneratedDependency>,
}

#[derive(Serialize)]
struct GeneratedPackage {
    name: String,
    version: String,
    edition: String,
    #[serde(rename = "rust-version")]
    rust_version: String,
    publish: bool,
}

#[derive(Serialize)]
struct GeneratedWorkspace {}

#[derive(Serialize)]
struct GeneratedDependency {
    #[serde(skip_serializing_if = "Option::is_none")]
    package: Option<String>,
    git: String,
    rev: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(rename = "default-features", skip_serializing_if = "Option::is_none")]
    default_features: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    features: Option<Vec<String>>,
}

/// One extension staged for generated composition.
#[derive(Clone, Debug)]
pub struct GeneratedExtension {
    /// Validated manifest embedded in the generated host.
    pub manifest: ExtensionManifest,
    /// Resolved Git origin of the selected package.
    pub origin: ResolvedGitOrigin,
    /// Manifest digest committed into the composition.
    pub manifest_digest: crate::locked::ManifestDigest,
}

/// Writes the generated Cargo project below one staging directory.
///
/// # Errors
/// Returns a typed host error when the generated project cannot be written.
pub fn generate(
    staging_dir: &Path,
    north_source: &str,
    north_revision: &str,
    features: &[String],
    extensions: &[GeneratedExtension],
    composition: &str,
) -> Result<PathBuf, HostError> {
    let project = staging_dir.to_path_buf();
    let src = project.join("src");
    std::fs::create_dir_all(&src).map_err(|_| HostError::Io)?;
    let mut dependencies: BTreeMap<String, GeneratedDependency> = BTreeMap::new();
    dependencies.insert(
        "north-daemon".to_owned(),
        GeneratedDependency {
            package: None,
            git: north_source.to_owned(),
            rev: north_revision.to_owned(),
            version: Some("=0.1.0".to_owned()),
            default_features: Some(false),
            features: if features.is_empty() {
                None
            } else {
                Some(features.to_vec())
            },
        },
    );
    dependencies.insert(
        "north-extension-api".to_owned(),
        GeneratedDependency {
            package: None,
            git: north_source.to_owned(),
            rev: north_revision.to_owned(),
            version: Some("=0.1.0".to_owned()),
            default_features: None,
            features: None,
        },
    );
    for (index, extension) in extensions.iter().enumerate() {
        dependencies.insert(
            format!("extension_{index:03}"),
            GeneratedDependency {
                package: Some(extension.origin.package().as_str().to_owned()),
                git: extension.origin.repository().as_str().to_owned(),
                rev: extension.origin.revision().as_str().to_owned(),
                version: None,
                default_features: None,
                features: None,
            },
        );
    }
    let manifest = GeneratedManifest {
        package: GeneratedPackage {
            name: "north-composed-host".to_owned(),
            version: "0.0.0".to_owned(),
            edition: "2024".to_owned(),
            rust_version: "1.94".to_owned(),
            publish: false,
        },
        workspace: GeneratedWorkspace {},
        dependencies,
    };
    let manifest_text =
        toml::to_string(&manifest).map_err(|_| HostError::Build(BuildError::Generation))?;
    let main_text = crate::render::render_main(extensions, composition);
    let manifest_len = u64::try_from(manifest_text.len()).unwrap_or(u64::MAX);
    let main_len = u64::try_from(main_text.len()).unwrap_or(u64::MAX);
    if manifest_len > GENERATED_LIMIT || main_len > GENERATED_LIMIT {
        return Err(HostError::Build(BuildError::LimitExceeded));
    }
    std::fs::write(project.join("Cargo.toml"), manifest_text).map_err(|_| HostError::Io)?;
    std::fs::write(src.join("main.rs"), main_text).map_err(|_| HostError::Io)?;
    Ok(project)
}

/// Builds the generated project and returns the executable path.
///
/// # Errors
/// Returns a typed host error when resolution, identity validation, or compilation fails.
pub fn build_project(project: &Path, profile: BuildProfile) -> Result<PathBuf, HostError> {
    let manifest_path = project.join("Cargo.toml");
    let manifest_text = manifest_path
        .to_str()
        .ok_or(HostError::Build(BuildError::Generation))?;
    let lock = crate::source::run_command(
        "cargo",
        &["generate-lockfile", "--manifest-path", manifest_text],
        None,
        1024 * 1024,
        std::time::Duration::from_secs(600),
    )?;
    if !lock.status.success() {
        return Err(HostError::Build(BuildError::CargoFailed(
            "generate-lockfile",
        )));
    }
    let metadata = cargo_metadata(&manifest_path, false)?;
    let identities: Vec<SourceIdentity> = metadata
        .packages
        .iter()
        .map(|package| SourceIdentity {
            name: package.name.clone(),
            version: package.version.to_string(),
            source: package.source.clone().unwrap_or_else(|| "path".to_owned()),
        })
        .collect();
    validate_canonical_identities(&identities)?;
    let built = crate::source::run_command(
        "cargo",
        &[
            "build",
            "--locked",
            "--profile",
            profile.cargo_arg(),
            "--manifest-path",
            manifest_text,
        ],
        None,
        1024 * 1024,
        std::time::Duration::from_secs(3600),
    )?;
    if !built.status.success() {
        return Err(HostError::Build(BuildError::CargoFailed("build")));
    }
    let executable = project
        .join("target")
        .join(profile.directory())
        .join("north-composed-host");
    if !executable.is_file() {
        return Err(HostError::Build(BuildError::CargoFailed(
            "artifact-missing",
        )));
    }
    Ok(executable)
}
