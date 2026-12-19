//! Private configuration-boundary unit tests; public startup behavior is covered in product tests.

#[allow(
    clippy::wildcard_imports,
    reason = "module split keeps the parent scope explicit"
)]
use super::*;

const MINIMAL: &str = r#"
[daemon]
listen = "127.0.0.1:0"
principal = "fixture"
scope = "fixture"

[supervisor]
parallelism = 1
recovery_bound = 8

"#;

#[test]
fn storage_is_optional_and_has_strict_variants() -> Result<(), ConfigError> {
    let settings = read_settings(MINIMAL.as_bytes())?;
    assert!(matches!(settings.storage, StorageSettings::Memory {}));
    let explicit = format!("{MINIMAL}\n[storage]\nbackend = \"memory\"\n");
    assert!(matches!(
        read_settings(explicit.as_bytes())?.storage,
        StorageSettings::Memory {}
    ));
    let sqlite = format!("{MINIMAL}\n[storage]\nbackend = \"sqlite\"\npath = \"/example/db\"\n");
    assert!(matches!(
        read_settings(sqlite.as_bytes())?.storage,
        StorageSettings::Sqlite { path }
            if path == Path::new("/example/db") && validate_absolute_path(&path).is_ok()
    ));
    Ok(())
}

#[test]
fn reject_invalid_toml_without_source_details() {
    for suffix in [
        "[storage]\nbackend = \"memory\"\npath = \"private-marker\"",
        "[storage]\nbackend = \"sqlite\"",
        "[storage]\nbackend = \"postgres\"",
        "[storage]\nbackend = \"sqlite\"\npath = null",
        "[storage]\nbackend = \"memory\"\nbackend = \"sqlite\"",
        "[daemon]\nlisten = \"127.0.0.1:9\"",
        "[unknown]\ntoken = \"private-marker\"",
    ] {
        assert!(
            matches!(
                read_settings(format!("{MINIMAL}\n{suffix}").as_bytes()),
                Err(ConfigError::Format)
            ),
            "invalid fixture was not rejected: {suffix}"
        );
    }
    for invalid in [
        b"{\"daemon\":{}}".as_slice(),
        b"\xff",
        b"token = \"private-marker\"",
    ] {
        assert!(matches!(read_settings(invalid), Err(ConfigError::Format)));
    }
    assert!(!format!("{:?}", ConfigError::Format).contains("private-marker"));
}

#[test]
fn bounded_read_accepts_exact_size_only() -> Result<(), ConfigError> {
    let limit = usize::try_from(CONFIG_LIMIT).map_err(|_| ConfigError::Invalid)?;
    let mut source = MINIMAL.as_bytes().to_vec();
    source.resize(limit, b' ');
    read_settings(source.as_slice())?;
    source.push(b' ');
    assert!(matches!(
        read_settings(source.as_slice()),
        Err(ConfigError::Format)
    ));
    Ok(())
}
