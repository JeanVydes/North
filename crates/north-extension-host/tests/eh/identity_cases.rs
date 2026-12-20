//! Package identity validation over real Cargo metadata.

use super::process::init_git_repo;
use super::support::{R, north_root, private_tempdir, write};
use north_extension_host::graph::{
    SourceIdentity, source_identities, validate_canonical_identities,
};
use north_extension_host::source::cargo_metadata;
use std::path::Path;

fn identities(manifest: &Path) -> R<Vec<SourceIdentity>> {
    Ok(source_identities(&cargo_metadata(manifest, true)?))
}

fn package(dir: &Path, name: &str, version: &str) -> R<std::path::PathBuf> {
    write(
        &dir.join("Cargo.toml"),
        &format!(
            "[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2021\"\n\n[workspace]\n"
        ),
    )?;
    write(&dir.join("src/lib.rs"), "pub fn marker() {}\n")?;
    Ok(dir.join("Cargo.toml"))
}

#[test]
fn workspace_metadata_tolerates_unrelated_duplicates() -> R {
    let root = north_root()?;
    let all = identities(&root.join("Cargo.toml"))?;
    // The workspace legitimately resolves multiple versions of unrelated
    // third-party crates; only shared contract crates are restricted.
    validate_canonical_identities(&all)?;
    Ok(())
}

#[test]
fn distinct_local_packages_are_distinguishable() -> R {
    let (_tmp, dir) = private_tempdir()?;
    let first = identities(&package(
        &dir.join("first"),
        "north-extension-api",
        "0.1.0",
    )?)?;
    let second = identities(&package(
        &dir.join("second"),
        "north-extension-api",
        "0.1.0",
    )?)?;
    let combined: Vec<SourceIdentity> = first.into_iter().chain(second).collect();
    // Same name and version from two local paths must not collapse into one
    // placeholder identity.
    let result = validate_canonical_identities(&combined);
    assert!(result.is_err(), "distinct path identities were merged");
    Ok(())
}

#[test]
fn local_and_git_packages_are_distinguishable() -> R {
    let (_tmp, dir) = private_tempdir()?;
    let local = identities(&package(
        &dir.join("local"),
        "north-extension-api",
        "0.1.0",
    )?)?;
    let repo = dir.join("remote");
    let remote_manifest = package(&repo, "north-extension-api", "0.1.0")?;
    init_git_repo(&repo)?;
    let remote = identities(&remote_manifest)?;
    let combined: Vec<SourceIdentity> = local.into_iter().chain(remote).collect();
    assert!(validate_canonical_identities(&combined).is_err());
    Ok(())
}

#[test]
fn same_registry_crate_versions_remain_independent() -> R {
    let identities = vec![
        SourceIdentity {
            name: "bitflags".to_owned(),
            version: "1.3.2".to_owned(),
            source: "registry+https://github.com/rust-lang/crates.io-index".to_owned(),
        },
        SourceIdentity {
            name: "bitflags".to_owned(),
            version: "2.4.0".to_owned(),
            source: "registry+https://github.com/rust-lang/crates.io-index".to_owned(),
        },
    ];
    validate_canonical_identities(&identities)?;
    Ok(())
}
