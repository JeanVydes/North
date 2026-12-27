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

#[test]
fn generic_remote_commands_validate_grammar_before_credentials() {
    let parse_args = |args: &[&str]| parse(args.iter().map(OsString::from));
    for invalid in [
        &[
            "events",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "--count",
            "0",
        ][..],
        &[
            "events",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "--after",
            "bad",
        ],
        &[
            "cancel",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
        ],
        &[
            "invoke",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "--resource",
            "nope",
            "test.run",
            "1",
            "{}",
        ],
        &[
            "invoke",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "--session",
            "s",
            "--agent",
            "a",
            "test.run",
            "1",
            "{}",
        ],
    ] {
        assert!(matches!(parse_args(invalid), Err(Error::Arguments)));
    }
    assert!(matches!(
        parse_args(&[
            "prompt",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "   ",
        ]),
        Err(Error::Prompt)
    ));
    assert!(matches!(
        parse_args(&[
            "submit",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "hello",
        ]),
        Err(Error::Credential)
    ));
    assert!(matches!(parse_args(&["--help"]), Ok(Action::Help)));
}

#[test]
fn service_session_options_are_mutually_exclusive_and_exclude_inference() {
    let parse_args = |args: &[&str]| parse(args.iter().map(OsString::from));
    for invalid in [
        &[
            "events",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "--service",
            "--agent",
            "assistant",
        ][..],
        &[
            "events",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "--service",
            "--session",
            "s",
        ],
        &[
            "prompt",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "--agent",
            "assistant",
            "hello",
        ],
        &[
            "submit",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "--agent",
            "assistant",
            "hello",
        ],
    ] {
        assert!(matches!(parse_args(invalid), Err(Error::Arguments)));
    }
    for valid in [
        &[
            "prompt",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "--service",
            "hello",
        ][..],
        &[
            "submit",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "--service",
            "hello",
        ],
    ] {
        assert!(matches!(parse_args(valid), Err(Error::Credential)));
    }
    assert!(matches!(
        parse_args(&[
            "invoke",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "--service",
            "test.run",
            "1",
            "{}",
        ]),
        Err(Error::Credential)
    ));
}

#[test]
fn generic_attach_and_offer_options_are_validated() {
    let parse_args = |args: &[&str]| parse(args.iter().map(OsString::from));
    for invalid in [
        &[
            "events",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "--access",
            "observe",
        ][..],
        &[
            "events",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "--session",
            "s",
            "--access",
            "replace:",
        ],
        &[
            "events",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "--offer",
            "Not Dotted",
        ],
        &[
            "invoke",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "--since",
            "1",
            "test.run",
            "1",
            "{}",
        ],
    ] {
        assert!(matches!(parse_args(invalid), Err(Error::Arguments)));
    }
    assert!(matches!(
        parse_args(&[
            "events",
            "--endpoint",
            "http://127.0.0.1",
            "--token-env",
            "NORTH_TEST",
            "--session",
            "s",
            "--access",
            "observe",
        ]),
        Err(Error::Credential)
    ));
}
