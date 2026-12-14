//! CLI argument and credential-name boundaries.
use super::{Action, Error, OsString, parse, valid_env};

#[test]
fn only_an_explicit_foreground_instance_can_be_launched() {
    let parse_args = |args: &[&str]| parse(args.iter().map(OsString::from));
    let service = ["service", "run", "--config", "profile.toml"];
    assert!(matches!(
        parse_args(&service), Ok(Action::Serve { config, instance: None }) if config == std::path::Path::new("profile.toml")
    ));
    for invalid in [
        &["service", "run"][..],
        &["service", "run", "--config", ""],
        &["service", "run", "--config", "a", "b"],
        &["service", "stop", "--pid", "1"],
        &[
            "prompt",
            "--endpoint",
            "http://127.0.0.1",
            "--token",
            "secret",
            "request",
        ],
    ] {
        assert!(matches!(parse_args(invalid), Err(Error::Arguments)));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn local_status_has_no_remote_or_owner_fallback() {
    let args = |args: &str| parse(args.split_ascii_whitespace().map(OsString::from));
    assert!(matches!(
        args("service status --instance /private/north.instance"),
        Ok(Action::Status(_))
    ));
    assert!(matches!(
        args("service run --config profile --instance /private/north.instance"),
        Ok(Action::Serve {
            instance: Some(_),
            ..
        })
    ));
    for invalid in [
        "service status --instance relative",
        "service status --instance http://localhost",
        "service status --instance /private/north.instance --token-env OWNER",
        "service status --config /profile",
        "service run --config profile --instance relative",
    ] {
        assert!(matches!(args(invalid), Err(Error::Arguments)));
    }
}

#[test]
fn environment_names_are_not_assignments_or_expansions() {
    assert!(valid_env("NORTH_TOKEN_1"));
    for name in ["", "=abc", "TOKEN=value", "$TOKEN", "2NAME", "with space"] {
        assert!(!valid_env(name));
    }
}
