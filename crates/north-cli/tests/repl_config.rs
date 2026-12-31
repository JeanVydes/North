//! Tests for `north_cli::repl::config`: XDG paths, strict schema v1 parsing,
//! `serde_ignored` warnings, forbidden secret fields, atomic save, and themes.

use north_cli::repl::config::{
    CONFIG_VERSION, ConfigError, ReplConfig, ThemeOverrides, load_config, resolve_config_path,
    resolve_theme, save_config, theme_suggestions,
};
use ratatui::style::Color;
use std::path::Path;

#[test]
fn explicit_path_override_wins_and_empty_rejected() {
    let custom = Path::new("/tmp/custom-north-repl.toml");
    assert_eq!(
        resolve_config_path(Some(custom)).ok().as_deref(),
        Some(custom)
    );
    assert!(matches!(
        resolve_config_path(Some(Path::new(""))),
        Err(ConfigError::MissingConfigDir)
    ));
}

#[test]
fn missing_file_returns_defaults_without_warnings() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let missing = temp.path().join("absent/repl.toml");
    let loaded = load_config(&missing)?;
    assert_eq!(loaded.config, ReplConfig::default());
    assert_eq!(loaded.warnings, Vec::<String>::new());
    assert_eq!(loaded.config.version, CONFIG_VERSION);
    Ok(())
}

#[test]
fn valid_v1_config_parses_separate_provider_model_and_reports_unknown_keys()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("repl.toml");
    std::fs::write(
        &path,
        r#"
version = 1
extra_root = true

[server]
url = "http://127.0.0.1:8080"
auth_env = "NORTH_REPL_TOKEN"

[model]
default_provider = "acme/edge"
default_model = "reasoning/alpha"

[reasoning]
default_effort = "high"

[ui]
theme = "bone"
reduced_motion = true
unknown_ui = 42
"#,
    )?;
    let loaded = load_config(&path)?;
    assert_eq!(
        loaded.config.model.default_provider.as_deref(),
        Some("acme/edge")
    );
    assert_eq!(
        loaded.config.model.default_model.as_deref(),
        Some("reasoning/alpha")
    );
    assert_eq!(loaded.config.ui.theme, "bone");
    assert!(loaded.config.ui.reduced_motion);
    assert!(loaded.warnings.iter().any(|w| w.contains("extra_root")));
    assert!(loaded.warnings.iter().any(|w| w.contains("unknown_ui")));
    Ok(())
}

#[test]
fn raw_bearer_tokens_and_bad_versions_or_urls_are_rejected()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    for (name, body) in [
        ("root_secret.toml", "version = 1\ntoken = \"sk-secret\"\n"),
        (
            "bearer.toml",
            "version = 1\n[server]\nbearer_token = \"secret\"\n",
        ),
    ] {
        let path = temp.path().join(name);
        std::fs::write(&path, body)?;
        assert!(matches!(
            load_config(&path),
            Err(ConfigError::ForbiddenSecret { .. })
        ));
    }

    for (name, body) in [
        ("empty_token.toml", "version = 1\n[server]\ntoken = \"\"\n"),
        (
            "space_token.toml",
            "version = 1\n[server]\ntoken = \"has space\"\n",
        ),
    ] {
        let path = temp.path().join(name);
        std::fs::write(&path, body)?;
        assert!(matches!(load_config(&path), Err(ConfigError::InvalidToken)));
    }

    let bad_ver = temp.path().join("ver.toml");
    std::fs::write(&bad_ver, "version = 9\n")?;
    assert!(matches!(
        load_config(&bad_ver),
        Err(ConfigError::UnsupportedVersion { found: 9 })
    ));

    let bad_env = temp.path().join("env.toml");
    std::fs::write(
        &bad_env,
        "version = 1\n[server]\nauth_env = \"1BAD-NAME\"\n",
    )?;
    assert!(matches!(
        load_config(&bad_env),
        Err(ConfigError::InvalidAuthEnv { .. })
    ));

    let bad_url = temp.path().join("url.toml");
    std::fs::write(&bad_url, "version = 1\n[server]\nurl = \"ftp://host:1\"\n")?;
    assert!(matches!(
        load_config(&bad_url),
        Err(ConfigError::InvalidUrl { .. })
    ));
    Ok(())
}

#[test]
fn atomic_save_sets_private_mode_and_roundtrips() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("nested/repl.toml");
    let mut cfg = ReplConfig::default();
    cfg.server.url = Some("https://north.example:8443".to_owned());
    cfg.server.auth_env = Some("NORTH_API_TOKEN".to_owned());
    cfg.ui.theme = "amoled".to_owned();
    save_config(&path, &cfg)?;

    let reloaded = load_config(&path)?;
    assert_eq!(reloaded.config, cfg);
    assert_eq!(reloaded.warnings, Vec::<String>::new());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path)?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    Ok(())
}

#[test]
fn builtin_and_custom_themes_resolve_and_validate_hex() -> Result<(), Box<dyn std::error::Error>> {
    let mut cfg = ReplConfig::default();
    for name in ["dark", "light", "bone", "amoled"] {
        assert!(resolve_theme(&cfg.ui, name).is_ok(), "theme {name}");
    }
    assert_eq!(
        resolve_theme(&cfg.ui, "amoled")?.background,
        Color::Rgb(0, 0, 0)
    );
    cfg.ui.themes.insert(
        "nord".to_owned(),
        ThemeOverrides {
            background: Some("#2E3440".to_owned()),
            primary: Some("#88C0D0".to_owned()),
            ..ThemeOverrides::default()
        },
    );
    assert!(theme_suggestions(&cfg.ui).contains(&"nord".to_owned()));
    let custom = resolve_theme(&cfg.ui, "nord")?;
    assert_eq!(custom.background, Color::Rgb(0x2E, 0x34, 0x40));
    assert_eq!(custom.primary, Color::Rgb(0x88, 0xC0, 0xD0));
    assert_eq!(custom.ring, Color::Rgb(0x88, 0xC0, 0xD0));

    cfg.ui.themes.insert(
        "broken".to_owned(),
        ThemeOverrides {
            background: Some("not-a-hex".to_owned()),
            ..ThemeOverrides::default()
        },
    );
    assert!(matches!(
        resolve_theme(&cfg.ui, "broken"),
        Err(ConfigError::InvalidColor { .. })
    ));
    assert!(matches!(
        resolve_theme(&cfg.ui, "missing"),
        Err(ConfigError::UnknownTheme { .. })
    ));
    Ok(())
}

#[test]
fn server_token_fallback_roundtrips_redacts_and_yields_to_env()
-> Result<(), Box<dyn std::error::Error>> {
    let secret = "fallback-repl-token-0123456789abcdef";
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("repl.toml");
    std::fs::write(
        &path,
        format!(
            "version = 1\n[server]\nurl = \"http://127.0.0.1:8080\"\nauth_env = \"NORTH_CLIENT_TOKEN\"\ntoken = \"{secret}\"\n"
        ),
    )?;
    let loaded = load_config(&path)?;
    assert_eq!(loaded.config.server.token.as_deref(), Some(secret));
    let dbg = format!("{:?}", loaded.config);
    assert!(!dbg.contains(secret), "secret leaked in Debug: {dbg}");
    assert!(dbg.contains("[REDACTED]"));

    let saved = temp.path().join("saved/repl.toml");
    save_config(&saved, &loaded.config)?;
    let reloaded = load_config(&saved)?;
    assert_eq!(reloaded.config.server.token.as_deref(), Some(secret));

    let args = north_cli::repl::ReplLaunchArgs::default();
    assert_eq!(
        north_cli::repl::app::resolve_bearer_with(&args, &loaded.config.server, |_| None),
        Ok(secret.to_owned())
    );
    assert_eq!(
        north_cli::repl::app::resolve_bearer_with(&args, &loaded.config.server, |k| {
            (k == "NORTH_CLIENT_TOKEN").then(|| "env-wins".to_owned())
        }),
        Ok("env-wins".to_owned())
    );
    let cli_args = north_cli::repl::ReplLaunchArgs {
        token_env: Some("EXPLICIT_ENV".to_owned()),
        ..north_cli::repl::ReplLaunchArgs::default()
    };
    assert!(
        north_cli::repl::app::resolve_bearer_with(&cli_args, &loaded.config.server, |_| None)
            .is_err()
    );
    assert_eq!(
        north_cli::repl::app::resolve_bearer_with(&cli_args, &loaded.config.server, |k| {
            (k == "EXPLICIT_ENV").then(|| "cli-env-wins".to_owned())
        }),
        Ok("cli-env-wins".to_owned())
    );
    Ok(())
}

#[test]
fn streaming_delivery_policy_defaults_parses_and_roundtrips()
-> Result<(), Box<dyn std::error::Error>> {
    use north_cli::repl::config::StreamingDeliveryPolicy;
    assert_eq!(
        ReplConfig::default().session.delivery,
        StreamingDeliveryPolicy::Steer
    );
    let temp = tempfile::tempdir()?;
    for (raw, expected, wire) in [
        ("steer", StreamingDeliveryPolicy::Steer, "steer"),
        ("queue", StreamingDeliveryPolicy::Queue, "enqueue"),
        ("enqueue", StreamingDeliveryPolicy::Queue, "enqueue"),
        ("interrupt", StreamingDeliveryPolicy::Interrupt, "interrupt"),
    ] {
        let p = temp.path().join(format!("{raw}.toml"));
        std::fs::write(
            &p,
            format!("version = 1\n[session]\ndelivery = \"{raw}\"\n"),
        )?;
        let loaded = load_config(&p)?;
        assert_eq!(loaded.config.session.delivery, expected);
        assert_eq!(loaded.config.session.delivery.wire_value(), wire);
    }
    Ok(())
}
