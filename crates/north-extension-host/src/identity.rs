//! Composition identity over ordered, validated extension inputs.

use crate::error::{ConfigError, HostError};
use crate::layout::sha256_hex;
use crate::lockfile::{self, CompositionDigest};
use crate::origin::GitRevision;
use north_extension_api::extension_api_version;
use std::fmt::Write as _;

/// The resolved inputs of one enabled extension.
#[derive(Clone)]
pub(crate) struct ResolvedExtension {
    /// Local alias at synchronization time.
    pub(crate) alias: north_extension_api::ExtensionAlias,
    /// Exact source origin.
    pub(crate) origin: crate::origin::ResolvedGitOrigin,
    /// Validated manifest.
    pub(crate) manifest: north_extension_api::ExtensionManifest,
    /// Digest of the manifest bytes.
    pub(crate) manifest_digest: crate::locked::ManifestDigest,
}

pub(crate) fn validated_features(features: &[String]) -> Result<Vec<String>, HostError> {
    let mut out: Vec<String> = Vec::new();
    for feature in features {
        if feature != "stock-sqlite" {
            return Err(HostError::Config(ConfigError::InvalidDeclaration(
                "unknown daemon feature",
            )));
        }
        if !out.iter().any(|existing| existing == feature) {
            out.push(feature.clone());
        }
    }
    out.sort();
    Ok(out)
}

pub(crate) fn composition_id(
    north_source: &str,
    north_revision: &GitRevision,
    features: &[String],
    target: &str,
    compiler: &str,
    profile: &str,
    ordered: &[&ResolvedExtension],
) -> CompositionDigest {
    let mut framed = String::new();
    let _ = writeln!(framed, "north-source\n{north_source}");
    let _ = writeln!(framed, "north-revision\n{north_revision}");
    let _ = writeln!(framed, "extension-api\n{}", extension_api_version());
    let _ = write!(
        framed,
        "launcher-format\n{}\n",
        lockfile::LAUNCHER_FORMAT_VERSION
    );
    let _ = writeln!(framed, "features\n{}", features.join(","));
    let _ = writeln!(framed, "target\n{target}");
    let _ = writeln!(framed, "compiler\n{compiler}");
    let _ = writeln!(framed, "profile\n{profile}");
    for item in ordered {
        let _ = writeln!(
            framed,
            "extension\n{}\n{}\n{}\n{}\n{}\n{}",
            item.manifest.id(),
            item.origin.package(),
            item.origin.repository(),
            item.origin.revision(),
            item.manifest.identity().version(),
            item.manifest_digest,
        );
    }
    CompositionDigest::from_digest_hex(sha256_hex(framed.as_bytes()))
}
