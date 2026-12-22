//! Unit tests for CLI argument parsing and environment name validation.

use super::{Action, Error, MAX_PROMPT_BYTES, OsString, parse, valid_env};

#[test]
fn only_an_explicit_foreground_instance_can_be_launched() {
    let parse_args = |args: &[&str]| parse(args.iter().map(OsString::from));
    let service = ["service", "run", "--config", "profile.toml"];
    assert!(matches!(
        parse_args(&service), Ok(Action::Serve(config)) if config == std::path::Path::new("profile.toml")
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

#[test]
fn environment_names_are_not_assignments_or_expansions() {
    assert!(valid_env("NORTH_TOKEN_1"));
    for name in ["", "=abc", "TOKEN=value", "$TOKEN", "2NAME", "with space"] {
        assert!(!valid_env(name));
    }
}

#[test]
fn reject_invalid_contracts_and_oversized_arguments_before_connecting() {
    let oversized = "x".repeat(MAX_PROMPT_BYTES.saturating_add(1));
    for tail in [
        &["invalid", "1", "{}"][..],
        &["test.run", "", "{}"],
        &["test.run", "1", &oversized],
        &["test.run", "1", "{}", "extra"],
    ] {
        let args = [
            "invoke",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
        ]
        .iter()
        .chain(tail)
        .map(OsString::from);
        assert!(matches!(parse(args), Err(Error::Arguments)));
    }
}
