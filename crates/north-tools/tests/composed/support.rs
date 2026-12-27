//! Support for the composed tool-contribution integration.

use super::fixtures;
use north_extension_host::build::BuildProfile;
use north_extension_host::commands::{SyncOptions, SyncOutcome};
use north_extension_host::layout::InstanceRoot;
use north_extension_host::source::{GitRevision, RepositoryUrl};
use std::error::Error;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::str::FromStr;

pub(super) type R<T = ()> = Result<T, Box<dyn Error>>;

/// Fixture-only daemon bearer credential.
pub(super) const TOKEN: &str = "north-fixture-only-control-secret-00001";

pub(super) fn private_tempdir() -> R<(tempfile::TempDir, PathBuf)> {
    let temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let dir = temp.path().canonicalize()?;
    Ok((temp, dir))
}

pub(super) fn write(path: &Path, content: &str) -> R {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content)?;
    Ok(())
}

pub(super) fn read(path: &Path) -> R<String> {
    Ok(fs::read_to_string(path)?)
}

pub(super) fn north_extensions_root() -> R<PathBuf> {
    // Integration tests run with the working directory at the package root.
    let package = std::env::current_dir()?.canonicalize()?;
    package
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| "workspace root".into())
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

fn commit(dir: &Path, message: &str) -> R<String> {
    git(dir, &["add", "-A"])?;
    git(dir, &["commit", "--quiet", "-m", message])?;
    git(dir, &["rev-parse", "HEAD"])
}

fn package(repo: &Path, name: &str, manifest: &str, extension: &str, source: &str) -> R {
    let root = repo.join(name);
    write(&root.join("Cargo.toml"), manifest)?;
    write(&root.join("extension.toml"), extension)?;
    write(&root.join("src/lib.rs"), source)?;
    Ok(())
}

/// Builds the candidate repository and returns `(repository, revision)`.
pub(super) fn prepare_repository(dir: &Path) -> R<(PathBuf, String)> {
    let repo = dir.join("extensions-repo");
    let revision = git(&north_extensions_root()?, &["rev-parse", "HEAD"])?;
    fs::create_dir_all(&repo)?;
    write(
        &repo.join("Cargo.toml"),
        &format!(
            r#"[workspace]
members = [
    "fixtures/consumers/example-tool-provider-a",
    "fixtures/consumers/example-tool-provider-b",
    "fixtures/consumers/example-tool-consumer",
]
resolver = "3"

[workspace.package]
version = "0.1.0"
edition = "2024"
rust-version = "1.94"
publish = false

[workspace.dependencies]
north-extension-api = {{ git = "https://github.com/JeanVydes/North", rev = "{revision}", version = "=0.1.0" }}
north-tools = {{ git = "https://github.com/JeanVydes/North", rev = "{revision}", version = "=0.1.0" }}
norte-core = {{ git = "https://github.com/JeanVydes/Norte", rev = "20b032abee7b0e3379cb7bf15791fa6028b439b4", version = "=0.1.0", default-features = false }}
async-trait = "0.1"
serde_json = "1"
"#
        ),
    )?;
    git(&repo, &["init", "--quiet"])?;
    git(
        &repo,
        &["config", "user.email", "north-test@example.invalid"],
    )?;
    git(&repo, &["config", "user.name", "North Test"])?;
    package(
        &repo,
        "fixtures/consumers/example-tool-provider-a",
        &fixtures::provider_a_manifest(),
        fixtures::PROVIDER_A_MANIFEST_TOML,
        fixtures::PROVIDER_A_SOURCE,
    )?;
    package(
        &repo,
        "fixtures/consumers/example-tool-provider-b",
        &fixtures::provider_b_manifest(),
        fixtures::PROVIDER_B_MANIFEST_TOML,
        fixtures::PROVIDER_B_SOURCE,
    )?;
    package(
        &repo,
        "fixtures/consumers/example-tool-consumer",
        &fixtures::consumer_manifest(),
        fixtures::CONSUMER_MANIFEST_TOML,
        fixtures::CONSUMER_SOURCE,
    )?;
    let rev = commit(&repo, "tool contribution fixtures")?;
    Ok((repo, rev))
}

/// Writes a daemon configuration declaring the tool extensions.
pub(super) fn write_config(path: &Path, repo: &Path, rev: &str) -> R {
    write(
        path,
        &format!(
            r#"[daemon]
listen = "127.0.0.1:0"
principal = "test-owner"
scope = "test"

[supervisor]
parallelism = 2
recovery_bound = 8

[extensions.provider-a]
git = "file://{repo}"
rev = "{rev}"
package = "example-tool-provider-a"

[extensions.provider-b]
git = "file://{repo}"
rev = "{rev}"
package = "example-tool-provider-b"

[extensions.consumer]
git = "file://{repo}"
rev = "{rev}"
package = "example-tool-consumer"
"#,
            repo = repo.display()
        ),
    )
}

fn options() -> R<SyncOptions> {
    let mut options = SyncOptions::new(RepositoryUrl::new("https://github.com/JeanVydes/North")?);
    let revision = git(&north_extensions_root()?, &["rev-parse", "HEAD"])?;
    options.north_revision = Some(GitRevision::from_str(&revision)?);
    options.profile = BuildProfile::Dev;
    Ok(options)
}

pub(super) fn sync(config: &Path) -> R<SyncOutcome> {
    Ok(north_extension_host::sync(config, &options()?)?)
}

pub(super) fn root(config: &Path) -> R<InstanceRoot> {
    let root = InstanceRoot::for_config(config)?;
    root.ensure_layout()?;
    Ok(root)
}
