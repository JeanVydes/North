//! Repository, configuration and synchronization for the inference test.

use super::fixtures;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(super) type R<T = ()> = Result<T, Box<dyn Error>>;

pub(super) const TOKEN: &str = "north-fixture-only-control-secret-00001";

/// Local North source used for candidate composition.
pub(super) struct NorthSource {
    pub(super) repo: PathBuf,
    pub(super) rev: String,
}

/// One prepared fixture repository.
pub(super) struct Fixture {
    pub(super) repo: PathBuf,
    pub(super) rev: String,
    pub(super) north: NorthSource,
}

pub(super) fn workspace_root() -> R<PathBuf> {
    // Integration tests run with the working directory at the package root.
    let package = std::env::current_dir()?.canonicalize()?;
    package
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| "workspace root".into())
}

fn copy_tree(source: &Path, target: &Path) -> R {
    fs::create_dir_all(target)?;
    let mut entries: Vec<PathBuf> = fs::read_dir(source)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    for entry in entries {
        let name = entry
            .file_name()
            .map(std::ffi::OsStr::to_os_string)
            .ok_or("entry name")?;
        if name == "target" || name == ".git" {
            continue;
        }
        let dest = target.join(&name);
        if entry.is_dir() {
            copy_tree(&entry, &dest)?;
        } else {
            fs::copy(&entry, &dest)?;
        }
    }
    Ok(())
}

fn git(dir: &Path, args: &[&str]) -> R<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

pub(super) fn write(path: &Path, content: &str) -> R {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content)?;
    Ok(())
}

fn package(repo: &Path, name: &str, manifest: &str, extension: &str, source: &str) -> R {
    let root = repo.join(name);
    write(&root.join("Cargo.toml"), manifest)?;
    if !extension.is_empty() {
        write(&root.join("extension.toml"), extension)?;
    }
    write(&root.join("src/lib.rs"), source)?;
    Ok(())
}

fn write_packages(repo: &Path) -> R {
    package(
        repo,
        "example-fixture-contracts",
        fixtures::CONTRACTS_MANIFEST,
        "",
        fixtures::CONTRACTS_SOURCE,
    )?;
    package(
        repo,
        "example-inference-probe",
        fixtures::PROBE_MANIFEST,
        fixtures::PROBE_MANIFEST_TOML,
        fixtures::PROBE_SOURCE,
    )?;
    package(
        repo,
        "example-inference-second",
        fixtures::SECOND_MANIFEST,
        fixtures::SECOND_MANIFEST_TOML,
        fixtures::SECOND_SOURCE,
    )?;
    package(
        repo,
        "multi-a",
        &fixtures::multi_manifest("example-multi-a"),
        &fixtures::multi_manifest_toml("example.multi-a"),
        fixtures::MULTI_A_SOURCE,
    )?;
    package(
        repo,
        "multi-b",
        &fixtures::multi_manifest("example-multi-b"),
        &fixtures::multi_manifest_toml("example.multi-b"),
        fixtures::MULTI_B_SOURCE,
    )?;
    package(
        repo,
        "multi-reader",
        fixtures::READER_MANIFEST,
        fixtures::READER_MANIFEST_TOML,
        fixtures::READER_SOURCE,
    )?;
    package(
        repo,
        "reserved",
        fixtures::RESERVED_MANIFEST,
        fixtures::RESERVED_MANIFEST_TOML,
        fixtures::RESERVED_SOURCE,
    )?;
    package(
        repo,
        "boom",
        fixtures::BOOM_MANIFEST,
        fixtures::BOOM_MANIFEST_TOML,
        fixtures::BOOM_SOURCE,
    )?;
    package(
        repo,
        "catalog-empty",
        fixtures::CATALOG_MANIFEST,
        fixtures::CATALOG_MANIFEST_TOML,
        fixtures::CATALOG_SOURCE,
    )?;
    Ok(())
}

fn workspace_manifest(north_url: &str, north_rev: &str) -> String {
    format!(
        r#"[workspace]
members = [
    "example-fixture-contracts",
    "example-inference-probe",
    "example-inference-second",
    "multi-a",
    "multi-b",
    "multi-reader",
    "reserved",
    "boom",
    "catalog-empty",
]
resolver = "3"

[workspace.package]
version = "0.1.0"
edition = "2024"
rust-version = "1.94"
publish = false

[workspace.dependencies]
north-extension-api = {{ git = "{north_url}", rev = "{north_rev}", version = "=0.1.0" }}
north-inference-api = {{ git = "{north_url}", rev = "{north_rev}", version = "=0.1.0" }}
north-selection = {{ git = "{north_url}", rev = "{north_rev}", version = "=0.1.0" }}
norte-core = {{ git = "https://github.com/JeanVydes/Norte", rev = "c9ce7b4c64aa18d62ddfce439d55dd9ae3f17f82", version = "=0.1.0", default-features = false }}
async-trait = "0.1"
tokio = {{ version = "1", features = ["rt", "macros", "sync", "time"] }}
"#
    )
}

/// Snapshots the working tree as a Git repository for exact local composition.
fn snapshot_north(dir: &Path) -> R<NorthSource> {
    let repo = dir.join("north-source");
    copy_tree(&workspace_root()?, &repo)?;
    git(&repo, &["init", "--quiet"])?;
    git(
        &repo,
        &["config", "user.email", "north-test@example.invalid"],
    )?;
    git(&repo, &["config", "user.name", "North Test"])?;
    git(&repo, &["add", "-A"])?;
    git(&repo, &["commit", "--quiet", "-m", "candidate"])?;
    let rev = git(&repo, &["rev-parse", "HEAD"])?;
    Ok(NorthSource { repo, rev })
}

/// Builds the candidate extension repository and its North source.
pub(super) fn prepare_repository(dir: &Path) -> R<Fixture> {
    let north = snapshot_north(dir)?;
    let repo = dir.join("extensions-repo");
    fs::create_dir_all(&repo)?;
    let north_url = format!("file://{}", north.repo.display());
    write(
        &repo.join("Cargo.toml"),
        &workspace_manifest(&north_url, &north.rev),
    )?;
    git(&repo, &["init", "--quiet"])?;
    git(
        &repo,
        &["config", "user.email", "north-test@example.invalid"],
    )?;
    git(&repo, &["config", "user.name", "North Test"])?;
    write_packages(&repo)?;
    git(&repo, &["add", "-A"])?;
    git(&repo, &["commit", "--quiet", "-m", "inference fixtures"])?;
    let rev = git(&repo, &["rev-parse", "HEAD"])?;
    Ok(Fixture { repo, rev, north })
}
