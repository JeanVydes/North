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
    let persistent = format!(
        "{MINIMAL}\n[storage]\nbackend = \"persistent-memory\"\npath = \"/example/mem\"\n[generation]\nmax_admissions_per_session_generation = 4\nmax_closed_sessions_per_generation = 2\n"
    );
    let parsed = read_settings(persistent.as_bytes())?;
    assert!(matches!(
        parsed.storage,
        StorageSettings::PersistentMemory { path, .. }
            if path == Path::new("/example/mem") && validate_absolute_path(&path).is_ok()
    ));
    let policy = parsed.generation.ok_or(ConfigError::Format)?.to_policy();
    assert_eq!(policy.max_admissions_per_session_generation.get(), 4);
    assert_eq!(policy.max_closed_sessions_per_generation.get(), 2);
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
fn retention_limits_default_merge_and_validate() -> Result<(), ConfigError> {
    let defaults = read_settings(MINIMAL.as_bytes())?;
    assert_eq!(defaults.retention.max_result_bytes(), 1024 * 1024);
    assert_eq!(defaults.retention.max_ttl_millis(), 300_000);
    assert!(defaults.retention.valid());

    let partial = format!("{MINIMAL}\n[retention]\nmax_result_bytes = 2048\n");
    let merged = read_settings(partial.as_bytes())?;
    assert_eq!(merged.retention.max_result_bytes(), 2048);
    assert_eq!(merged.retention.max_ttl_millis(), 300_000);
    assert!(merged.retention.valid());

    for invalid in [
        "[retention]\nmax_result_bytes = 0\n",
        "[retention]\nowner_bytes = 1024\ntotal_bytes = 512\n",
        "[retention]\nowner_results = 4\ntotal_results = 2\n",
        "[retention]\nmax_result_bytes = 2048\nowner_bytes = 1024\n",
        "[retention]\nunknown = 1\n",
    ] {
        match read_settings(format!("{MINIMAL}\n{invalid}").as_bytes()) {
            Ok(settings) => assert!(!settings.retention.valid(), "{invalid} unexpectedly valid"),
            Err(ConfigError::Format) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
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

#[test]
fn daemon_token_is_fallback_only_and_validated() -> Result<(), ConfigError> {
    let fallback_token = "fallback-daemon-token-0123456789abcdef";
    let env_token = "override-daemon-token-0123456789abcdef";
    let with_token = r#"
[daemon]
listen = "127.0.0.1:0"
principal = "fixture"
scope = "fixture"
token = "fallback-daemon-token-0123456789abcdef"

[supervisor]
parallelism = 1
recovery_bound = 8
"#;
    let settings = read_settings(with_token.as_bytes())?;
    assert_eq!(settings.daemon.token.as_deref(), Some(fallback_token));
    assert_eq!(
        resolve_daemon_bearer(
            Err(std::env::VarError::NotPresent),
            settings.daemon.token.clone()
        )?,
        fallback_token
    );
    assert_eq!(
        resolve_daemon_bearer(Ok(env_token.to_owned()), settings.daemon.token)?,
        env_token
    );
    assert!(matches!(
        resolve_daemon_bearer(Err(std::env::VarError::NotPresent), None),
        Err(ConfigError::Credential)
    ));
    assert!(matches!(
        resolve_daemon_bearer(
            Err(std::env::VarError::NotUnicode(std::ffi::OsString::from(
                "bad"
            ))),
            Some(fallback_token.to_owned())
        ),
        Err(ConfigError::Credential)
    ));

    let bad = RuntimeSettings {
        listen: "127.0.0.1:0".parse().map_err(|_| ConfigError::Invalid)?,
        bearer: "too short".to_owned(),
        owner: Owner::new(
            PrincipalId::new("fixture").map_err(|_| ConfigError::Invalid)?,
            ScopeId::new("fixture").map_err(|_| ConfigError::Invalid)?,
        ),
        parallelism: NonZeroUsize::MIN,
        recovery_bound: NonZeroUsize::MIN,
    };
    let err = bad.validate().err().ok_or(ConfigError::Invalid)?;
    assert!(matches!(err, ConfigError::Credential));
    assert!(!err.to_string().contains("too short"));
    Ok(())
}
