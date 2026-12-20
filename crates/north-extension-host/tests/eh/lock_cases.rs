//! EH-A06: lockfile and artifact boundary validation.

use super::support::{R, private_tempdir, write};
use north_extension_host::error::{ArtifactError, HostError, LockError};
use north_extension_host::layout::InstanceRoot;
use north_extension_host::locked::{ArtifactDigest, CompositionDigest};
use std::fs;

const REV: &str = "0123456789abcdef0123456789abcdef01234567";
const DIGEST_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const DIGEST_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn base_lock() -> String {
    format!(
        "format = 2\n\
         north_source = \"https://github.com/JeanVydes/North\"\n\
         north_revision = \"{REV}\"\n\
         extension_api = \"0.1.0\"\n\
         launcher_format = 1\n\
         composition = \"{DIGEST_A}\"\n\
         declaration_digest = \"{DIGEST_B}\"\n\
         features = []\n\
         profile = \"dev\"\n\
         extensions = []\n"
    )
}

fn load_text(
    dir: &std::path::Path,
    text: &str,
) -> Result<north_extension_host::ExtensionLock, HostError> {
    let path = dir.join("extensions.lock");
    std::fs::write(&path, text).map_err(|_| HostError::Io)?;
    north_extension_host::lockfile::load(&path)
}

fn expect_lock(
    dir: &std::path::Path,
    text: &str,
    predicate: fn(&HostError) -> bool,
    label: &str,
) -> R {
    match load_text(dir, text) {
        Ok(_) => Err(format!("{label} must be rejected").into()),
        Err(error) if predicate(&error) => Ok(()),
        Err(error) => Err(format!("{label}: unexpected error {error:?}").into()),
    }
}

#[test]
fn lockfile_semantics_are_validated() -> R {
    let (_tmp, dir) = private_tempdir()?;
    assert!(load_text(&dir, &base_lock()).is_ok());

    let is_format = |error: &HostError| matches!(error, HostError::Lock(LockError::Format));
    let bad_digest = base_lock().replace(DIGEST_A, "zzzz");
    expect_lock(&dir, &bad_digest, is_format, "invalid digest")?;
    let bad_source = base_lock().replace("https://github.com/JeanVydes/North", "not a url");
    expect_lock(&dir, &bad_source, is_format, "invalid source identity")?;
    let bad_profile = base_lock().replace("profile = \"dev\"", "profile = \"debug\"");
    expect_lock(&dir, &bad_profile, is_format, "profile is a cargo arg")?;
    let unknown_field = base_lock().replace("extensions = []", "extensions = []\nextra = 1");
    expect_lock(&dir, &unknown_field, is_format, "unknown field")?;
    let duplicate = format!(
        "{}extensions = [{}]",
        base_lock().replace("extensions = []\n", ""),
        format_args!(
            "{{ alias = \"one\", identity = \"example.one\", version = \"0.1.0\", origin = {{ repository = \"https://example.invalid/r\", revision = \"{REV}\", package = \"p\" }}, manifest_digest = \"{DIGEST_A}\" }},\
             {{ alias = \"two\", identity = \"example.one\", version = \"0.1.0\", origin = {{ repository = \"https://example.invalid/r\", revision = \"{REV}\", package = \"p\" }}, manifest_digest = \"{DIGEST_A}\" }}"
        )
    );
    expect_lock(&dir, &duplicate, is_format, "duplicate identity")?;
    let old_format = base_lock().replace("format = 2", "format = 1");
    expect_lock(
        &dir,
        &old_format,
        |e| matches!(e, HostError::Lock(LockError::UnsupportedVersion)),
        "old format",
    )?;
    let wrong_api = base_lock().replace("extension_api = \"0.1.0\"", "extension_api = \"9.9.9\"");
    expect_lock(
        &dir,
        &wrong_api,
        |e| matches!(e, HostError::Lock(LockError::IncompatibleApi)),
        "incompatible api",
    )?;
    Ok(())
}

#[test]
fn artifact_paths_are_derived_and_type_checked() -> R {
    let (_tmp, dir) = private_tempdir()?;
    let config = dir.join("north.toml");
    write(
        &config,
        "[daemon]\nlisten = \"127.0.0.1:0\"\nprincipal = \"p\"\nscope = \"s\"\n[supervisor]\nparallelism = 1\nrecovery_bound = 8\n",
    )?;
    let root = InstanceRoot::for_config(&config)?;
    root.ensure_layout()?;
    let composition = CompositionDigest::parse_hex(DIGEST_A)?;
    let digest = ArtifactDigest::parse_hex(DIGEST_B)?;
    let path = north_extension_host::artifact::path_for(&root, &composition, &digest);
    assert!(path.starts_with(root.builds()));
    assert!(path.ends_with("north-composed-host"));

    // A symlink or nonregular file at the derived path never verifies.
    fs::create_dir_all(path.parent().ok_or("parent")?)?;
    std::os::unix::fs::symlink("/bin/true", &path)?;
    let linked = north_extension_host::artifact::verify(&path, &digest);
    assert!(matches!(
        linked,
        Err(HostError::Artifact(ArtifactError::DigestMismatch))
    ));
    fs::remove_file(&path)?;
    fs::create_dir(&path)?;
    let directory = north_extension_host::artifact::verify(&path, &digest);
    assert!(matches!(
        directory,
        Err(HostError::Artifact(ArtifactError::DigestMismatch))
    ));
    Ok(())
}
