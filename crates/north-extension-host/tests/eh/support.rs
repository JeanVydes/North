//! Shared helpers for the Stage A acceptance suite.

use super::process::{copy_tree, run_git, snapshot_north_source};
use std::error::Error;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub(super) type R<T = ()> = Result<T, Box<dyn Error>>;

pub(super) fn some_text(value: Option<String>) -> R<String> {
    value.ok_or_else(|| "missing value".into())
}

pub(super) fn private_tempdir() -> R<(tempfile::TempDir, PathBuf)> {
    let home = std::env::var_os("HOME").ok_or("HOME")?;
    let temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(home)?;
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
    if path.is_file() {
        Ok(fs::read_to_string(path)?)
    } else {
        Err(format!("missing file {}", path.display()).into())
    }
}

pub(super) fn north_root() -> R<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| "workspace root".into())
}

pub(super) fn minimal_config() -> &'static str {
    "[daemon]\nlisten = \"127.0.0.1:0\"\nprincipal = \"test-owner\"\nscope = \"test\"\n[supervisor]\nparallelism = 1\nrecovery_bound = 8\n"
}

pub(super) fn commit_all(dir: &Path, message: &str) -> R<String> {
    run_git(dir, &["add", "-A"])?;
    run_git(dir, &["commit", "--quiet", "-m", message])?;
    run_git(dir, &["rev-parse", "HEAD"])
}

/// Builds an isolated fixture Git repository pinned to a North snapshot.
pub(super) fn prepare_fixture_repo(parent: &Path) -> R<(PathBuf, String, String, PathBuf, String)> {
    let (north_repo, north_rev) = snapshot_north_source(parent)?;
    let root = north_root()?;
    let source_root = root.join("fixtures").join("extensions");
    let repo = parent.join("fixture-repo");
    for name in ["example-provider", "example-consumer", "example-observer"] {
        copy_tree(&source_root.join(name), &repo.join(name))?;
        let manifest = repo.join(name).join("Cargo.toml");
        let text = read(&manifest)?;
        let rewritten = text.replace(
            "path = \"../../../crates/north-extension-api\"",
            &format!(
                "git = \"file://{}\", rev = \"{north_rev}\"",
                north_repo.display()
            ),
        );
        if rewritten == text {
            return Err("fixture manifest rewrite failed".into());
        }
        write(&manifest, &rewritten)?;
    }
    fs::create_dir_all(&repo)?;
    run_git(&repo, &["init", "--quiet"])?;
    run_git(
        &repo,
        &["config", "user.email", "north-test@example.invalid"],
    )?;
    run_git(&repo, &["config", "user.name", "North Test"])?;
    let rev1 = commit_all(&repo, "fixture packages")?;
    write(&repo.join("README.md"), "second revision\n")?;
    let rev2 = commit_all(&repo, "readme")?;
    Ok((repo, rev1, rev2, north_repo, north_rev))
}

/// Renders the extensions section for one fixture revision.
pub(super) fn extensions_section(
    repo: &Path,
    rev: &str,
    observer_alias: &str,
    observer_disabled: bool,
) -> String {
    let repo = repo.display();
    format!(
        "[extensions]\nprovider = {{ git = \"file://{repo}\", rev = \"{rev}\", package = \"example-provider\" }}\nconsumer = {{ git = \"file://{repo}\", rev = \"{rev}\", package = \"example-consumer\" }}\n{observer_alias} = {{ git = \"file://{repo}\", rev = \"{rev}\", package = \"example-observer\", disabled = {observer_disabled} }}\n"
    )
}

/// Synchronizes one fixture instance through the host library.
pub(super) fn sync_fixture(
    config: &Path,
    north_repo: &Path,
    north_rev: &str,
    profile: north_extension_host::build::BuildProfile,
) -> R<north_extension_host::SyncOutcome> {
    use north_extension_host::commands::SyncOptions;
    use north_extension_host::source::{GitRevision, RepositoryUrl};
    use std::str::FromStr;
    let source = RepositoryUrl::new(&format!("file://{}", north_repo.display()))?;
    let mut options = SyncOptions::new(source);
    options.north_revision = Some(GitRevision::from_str(north_rev)?);
    options.profile = profile;
    Ok(north_extension_host::sync(config, &options)?)
}

static HEAVY: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Serializes scenarios that compile a generated host: parallel Cargo builds
/// share the package cache and can starve daemon readiness.
pub(super) fn heavy_guard() -> std::sync::MutexGuard<'static, ()> {
    HEAVY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
