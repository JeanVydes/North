//! EH-02, EH-03 and EH-04: configuration decoding and sync rejection cases.

use super::support::{R, private_tempdir, some_text, write};
use north_extension_host::build::BuildProfile;
use north_extension_host::commands::{SyncOptions, SyncOutcome};
use north_extension_host::config::{Activation, ExtensionsConfig};
use north_extension_host::error::{ConfigError, HostError};
use north_extension_host::layout::InstanceRoot;
use north_extension_host::source::RepositoryUrl;
use std::path::Path;

fn options() -> R<SyncOptions> {
    Ok(SyncOptions {
        north_revision: None,
        north_source: RepositoryUrl::new("https://github.com/JeanVydes/North")?,
        features: Vec::new(),
        profile: BuildProfile::Dev,
        reserved_services: std::collections::BTreeSet::new(),
    })
}

#[test]
fn eh02_disabled_only_does_not_compile() -> R {
    let (_tmp, dir) = private_tempdir()?;
    let config = dir.join("north.toml");
    write(
        &config,
        "[extensions]\nfixture = { git = \"https://github.com/example/fixture\", rev = \"0123456789abcdef0123456789abcdef01234567\", package = \"fixture\", disabled = true }\n",
    )?;
    let outcome = north_extension_host::sync(&config, &options()?)?;
    assert!(matches!(outcome, SyncOutcome::NoExtensions));
    let root = InstanceRoot::for_config(&config)?;
    assert!(!root.lockfile().exists());
    assert!(root.builds().read_dir()?.next().is_none());
    Ok(())
}

#[test]
fn eh03_enabled_registry_source_is_rejected() -> R {
    let (_tmp, dir) = private_tempdir()?;
    for document in [
        "[extensions]\nfixture = \"plugin-name\"\n",
        "[extensions]\nfixture = { name = \"plugin-name\", version = \"0.1\" }\n",
    ] {
        let config = dir.join("north.toml");
        write(&config, document)?;
        let Err(error) = north_extension_host::sync(&config, &options()?) else {
            return Err("registry source must be rejected".into());
        };
        assert!(
            matches!(error, HostError::Config(ConfigError::UnsupportedSource)),
            "document {document:?} in {}: {error:?}",
            dir.display()
        );
    }
    Ok(())
}

#[test]
fn eh04_invalid_declarations_are_rejected() {
    let cases: Vec<(&str, &str)> = vec![
        (
            "bad revision",
            "[extensions]\nx = { git = \"https://github.com/example/r\", rev = \"main\" }\n",
        ),
        (
            "short revision",
            "[extensions]\nx = { git = \"https://github.com/example/r\", rev = \"abc123\" }\n",
        ),
        (
            "uppercase revision",
            "[extensions]\nx = { git = \"https://github.com/example/r\", rev = \"0123456789ABCDEF0123456789ABCDEF01234567\" }\n",
        ),
        (
            "query url",
            "[extensions]\nx = { git = \"https://github.com/example/r?x=1\", rev = \"0123456789abcdef0123456789abcdef01234567\" }\n",
        ),
        (
            "credential url",
            "[extensions]\nx = { git = \"https://user@example.com/r\", rev = \"0123456789abcdef0123456789abcdef01234567\" }\n",
        ),
        (
            "shell url",
            "[extensions]\nx = { git = \"https://github.com/example/r;rm\", rev = \"0123456789abcdef0123456789abcdef01234567\" }\n",
        ),
        (
            "unknown field",
            "[extensions]\nx = { git = \"https://github.com/example/r\", rev = \"0123456789abcdef0123456789abcdef01234567\", bogus = true }\n",
        ),
        (
            "both sources",
            "[extensions]\nx = { name = \"p\", git = \"https://github.com/example/r\", rev = \"0123456789abcdef0123456789abcdef01234567\" }\n",
        ),
        ("bad alias", "[extensions]\nBad_Alias = \"plugin\"\n"),
        (
            "bad package",
            "[extensions]\nx = { git = \"https://github.com/example/r\", rev = \"0123456789abcdef0123456789abcdef01234567\", package = \"1bad\" }\n",
        ),
    ];
    for (label, document) in cases {
        let decoded = north_extension_host::config::decode(document.as_bytes());
        assert!(decoded.is_err(), "{label} must be rejected");
    }
}

#[test]
fn eh04_oversized_config_is_rejected() -> R {
    let (_tmp, dir) = private_tempdir()?;
    let config = dir.join("north.toml");
    let mut document = String::from("[extensions]\n");
    document.push_str(&"x".repeat(70 * 1024));
    write(&config, &document)?;
    let Err(error) = north_extension_host::config::load(&config) else {
        return Err("oversized config must be rejected".into());
    };
    assert!(
        matches!(error, HostError::Config(ConfigError::TooLarge)),
        "{error:?}"
    );
    Ok(())
}

#[test]
fn declaration_forms_decode_to_typed_sources() -> R {
    let dir = Path::new("unused");
    let _ = dir;
    let decoded: ExtensionsConfig = north_extension_host::config::decode(
        b"[extensions]\na = \"plugin-a\"\nb = { name = \"plugin-b\", version = \"0.1\", disabled = true }\nc = { git = \"https://github.com/example/repo\", rev = \"0123456789abcdef0123456789abcdef01234567\" }\nd = { git = \"https://github.com/example/repo\", rev = \"0123456789abcdef0123456789abcdef01234567\", package = \"other-pkg\" }\n",
    )?;
    assert_eq!(decoded.declarations().len(), 4);
    assert_eq!(decoded.declarations()[1].activation(), Activation::Disabled);
    let git = decoded.declarations()[2].git().ok_or("git declaration")?;
    assert_eq!(git.package().as_str(), "c");
    assert_eq!(
        some_text(Some(
            decoded.declarations()[3]
                .git()
                .ok_or("git")?
                .package()
                .as_str()
                .to_owned()
        ))?,
        "other-pkg"
    );
    Ok(())
}
