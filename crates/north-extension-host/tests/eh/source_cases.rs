//! EH-A03 and EH-A04: exact sources, OS locking and manifest provenance.

use super::process::init_git_repo;
use super::support::{R, private_tempdir, read, write};
use north_extension_api::PackageName;
use north_extension_host::error::HostError;
use north_extension_host::layout::InstanceRoot;
use north_extension_host::locking::SyncLock;
use north_extension_host::source::{
    GitRevision, RepositoryUrl, ResolvedGitOrigin, resolve_package,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::str::FromStr;
use std::time::{Duration, Instant};

fn extension_toml(id: &str, version: &str) -> String {
    format!(
        "[extension]\nid = \"{id}\"\nname = \"Fixture\"\nversion = \"{version}\"\n\n[compatibility]\nextension_api = \"0.1.0\"\n\n[provides.\"test.service\"]\nversion = \"0.1.0\"\n"
    )
}

fn single_repo(
    parent: &Path,
    dir: &str,
    package: &str,
    id: &str,
    version: &str,
) -> R<(PathBuf, String)> {
    let repo = parent.join(dir);
    write(
        &repo.join("Cargo.toml"),
        &format!(
            "[package]\nname = \"{package}\"\nversion = \"{version}\"\nedition = \"2021\"\n\n[workspace]\n"
        ),
    )?;
    write(&repo.join("extension.toml"), &extension_toml(id, version))?;
    write(&repo.join("src/lib.rs"), "pub fn marker() {}\n")?;
    Ok((repo.clone(), init_git_repo(&repo)?))
}

fn origin(repo: &Path, rev: &str, package: &str) -> R<ResolvedGitOrigin> {
    Ok(ResolvedGitOrigin::new(
        RepositoryUrl::new(&format!("file://{}", repo.display()))?,
        GitRevision::from_str(rev)?,
        PackageName::from_str(package)?,
    ))
}

#[test]
fn dirty_cached_manifest_is_reconstructed() -> R {
    let (_tmp, dir) = private_tempdir()?;
    let (repo, rev) = single_repo(&dir, "repo", "solo-pkg", "example.solo", "0.1.0")?;
    let origin = origin(&repo, &rev, "solo-pkg")?;
    let cache = dir.join("cache");
    let first = resolve_package(&origin, &cache)?;
    assert_eq!(first.version.to_string(), "0.1.0");
    write(&cache.join("extension.toml"), "broken = [\n")?;
    let second = resolve_package(&origin, &cache)?;
    let manifest =
        north_extension_host::manifest::load(&second.package_dir.join("extension.toml"))?;
    assert_eq!(manifest.id().as_str(), "example.solo");
    assert!(read(&cache.join("extension.toml"))?.contains("example.solo"));
    Ok(())
}

#[test]
fn wrong_origin_is_reconstructed() -> R {
    let (_tmp, dir) = private_tempdir()?;
    let (good, good_rev) = single_repo(&dir, "good", "solo-pkg", "example.good", "0.1.0")?;
    let (bad, bad_rev) = single_repo(&dir, "bad", "solo-pkg", "example.bad", "9.9.9")?;
    let good_origin = origin(&good, &good_rev, "solo-pkg")?;
    let cache = dir.join("cache");
    let bad_origin = origin(&bad, &bad_rev, "solo-pkg")?;
    resolve_package(&bad_origin, &cache)?;
    let resolved = resolve_package(&good_origin, &cache)?;
    let manifest =
        north_extension_host::manifest::load(&resolved.package_dir.join("extension.toml"))?;
    assert_eq!(manifest.id().as_str(), "example.good");
    assert_eq!(resolved.version.to_string(), "0.1.0");
    Ok(())
}

#[test]
fn missing_commit_and_dependency_only_package_are_rejected() -> R {
    let (_tmp, dir) = private_tempdir()?;
    let (repo, _rev) = single_repo(&dir, "repo", "solo-pkg", "example.solo", "0.1.0")?;
    let missing = origin(&repo, &"0".repeat(40), "solo-pkg")?;
    assert!(resolve_package(&missing, &dir.join("cache-missing")).is_err());

    let (beta_repo, beta_rev) = single_repo(&dir, "beta", "beta-pkg", "example.beta", "0.1.0")?;
    let root = dir.join("alpha-root");
    write(
        &root.join("Cargo.toml"),
        &format!(
            "[package]\nname = \"alpha-pkg\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n\n[dependencies]\nbeta-pkg = {{ git = \"file://{}\", rev = \"{beta_rev}\" }}\n",
            beta_repo.display()
        ),
    )?;
    write(
        &root.join("extension.toml"),
        &extension_toml("example.alpha", "0.1.0"),
    )?;
    write(&root.join("src/lib.rs"), "pub fn marker() {}\n")?;
    let alpha_rev = init_git_repo(&root)?;
    let beta_origin = origin(&root, &alpha_rev, "beta-pkg")?;
    let error = resolve_package(&beta_origin, &dir.join("cache-beta"));
    assert!(
        matches!(
            error,
            Err(HostError::Source(
                north_extension_host::error::SourceError::PackageNotFound
            ))
        ),
        "{error:?}"
    );
    let alpha_origin = origin(&root, &alpha_rev, "alpha-pkg")?;
    assert!(resolve_package(&alpha_origin, &dir.join("cache-alpha")).is_ok());
    Ok(())
}

#[test]
fn symlink_manifest_escape_is_rejected() -> R {
    let (_tmp, dir) = private_tempdir()?;
    let outside = dir.join("outside");
    write(
        &outside.join("Cargo.toml"),
        "[package]\nname = \"link-pkg\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )?;
    write(
        &outside.join("extension.toml"),
        &extension_toml("example.link", "0.1.0"),
    )?;
    write(&outside.join("src/lib.rs"), "pub fn marker() {}\n")?;
    let repo = dir.join("repo");
    write(
        &repo.join("Cargo.toml"),
        "[workspace]\nmembers = [\"linkpkg\"]\nresolver = \"2\"\n",
    )?;
    std::os::unix::fs::symlink(&outside, repo.join("linkpkg"))?;
    let rev = init_git_repo(&repo)?;
    let origin = origin(&repo, &rev, "link-pkg")?;
    let error = resolve_package(&origin, &dir.join("cache"));
    assert!(
        matches!(
            error,
            Err(HostError::Source(
                north_extension_host::error::SourceError::ManifestOutsideSource
            ))
        ),
        "{error:?}"
    );
    Ok(())
}

#[test]
fn multiple_packages_select_exactly_one() -> R {
    let (_tmp, dir) = private_tempdir()?;
    let repo = dir.join("repo");
    write(
        &repo.join("Cargo.toml"),
        "[workspace]\nmembers = [\"one\", \"two\"]\nresolver = \"2\"\n",
    )?;
    for (folder, package, id) in [
        ("one", "one-pkg", "example.one"),
        ("two", "two-pkg", "example.two"),
    ] {
        write(
            &repo.join(folder).join("Cargo.toml"),
            &format!("[package]\nname = \"{package}\"\nversion = \"0.2.0\"\nedition = \"2021\"\n"),
        )?;
        write(
            &repo.join(folder).join("extension.toml"),
            &extension_toml(id, "0.2.0"),
        )?;
        write(
            &repo.join(folder).join("src/lib.rs"),
            "pub fn marker() {}\n",
        )?;
    }
    let rev = init_git_repo(&repo)?;
    let resolved = resolve_package(&origin(&repo, &rev, "two-pkg")?, &dir.join("cache"))?;
    let manifest =
        north_extension_host::manifest::load(&resolved.package_dir.join("extension.toml"))?;
    assert_eq!(manifest.id().as_str(), "example.two");
    assert_eq!(resolved.version.to_string(), "0.2.0");
    Ok(())
}

#[test]
fn sigkill_releases_the_os_sync_lock() -> R {
    let (_tmp, dir) = private_tempdir()?;
    let config = dir.join("north.toml");
    write(&config, super::support::minimal_config())?;
    let root = InstanceRoot::for_config(&config)?;
    root.ensure_layout()?;
    let lock_path = root.locks().join("sync.lock");
    let ready = dir.join("holder.ready");
    let script = "import fcntl,sys,time; f=open(sys.argv[1],'a+'); fcntl.flock(f, fcntl.LOCK_EX); open(sys.argv[2],'w').write('ready'); time.sleep(60)";
    let mut holder = Command::new("python3")
        .args(["-c", script])
        .arg(&lock_path)
        .arg(&ready)
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready.exists() {
        if Instant::now() >= deadline {
            let _ = holder.kill();
            return Err("lock holder did not become ready".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let blocked = SyncLock::acquire(&root);
    assert!(matches!(blocked, Err(HostError::SyncInProgress)));
    holder.kill()?;
    let _ = holder.wait();
    let acquired = SyncLock::acquire(&root)?;
    drop(acquired);
    Ok(())
}

#[test]
fn ignored_or_untracked_manifests_do_not_participate() -> R {
    let (_tmp, dir) = private_tempdir()?;
    let repo = dir.join("ignored");
    write(&repo.join(".gitignore"), "extension.toml\n")?;
    write(
        &repo.join("Cargo.toml"),
        "[package]\nname = \"ignore-pkg\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )?;
    write(&repo.join("src/lib.rs"), "pub fn marker() {}\n")?;
    // Present on disk, ignored, and absent from the committed tree.
    write(
        &repo.join("extension.toml"),
        &extension_toml("example.ignored", "0.1.0"),
    )?;
    let rev = init_git_repo(&repo)?;
    let ignored_origin = origin(&repo, &rev, "ignore-pkg")?;
    let error = resolve_package(&ignored_origin, &dir.join("cache-ignored"));
    assert!(
        matches!(
            error,
            Err(HostError::Source(
                north_extension_host::error::SourceError::ManifestNotTracked
            ))
        ),
        "{error:?}"
    );

    let repo = dir.join("untracked-cargo");
    write(&repo.join(".gitignore"), "Cargo.toml\n")?;
    write(
        &repo.join("Cargo.toml"),
        "[package]\nname = \"untracked-pkg\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )?;
    write(&repo.join("src/lib.rs"), "pub fn marker() {}\n")?;
    write(
        &repo.join("extension.toml"),
        &extension_toml("example.untracked", "0.1.0"),
    )?;
    let rev = init_git_repo(&repo)?;
    let untracked_origin = origin(&repo, &rev, "untracked-pkg")?;
    let error = resolve_package(&untracked_origin, &dir.join("cache-untracked"));
    assert!(
        matches!(
            error,
            Err(HostError::Source(
                north_extension_host::error::SourceError::ManifestNotTracked
            ))
        ),
        "{error:?}"
    );
    Ok(())
}
