//! Admission-time configuration failures must not open a connection.

use super::{CredentialVariable, ProviderConfig, ProviderError, check_endpoint, open};
use std::error::Error;
use url::Url;

#[test]
fn credential_references_are_not_arbitrary_environment_access() {
    for name in [
        "PATH",
        "_API_KEY",
        "1X_API_KEY",
        "bad_API_KEY",
        "X_API_KEY\n",
        "A-B_API_KEY",
        "É_API_KEY",
        "NORTH_PROVIDER_KEY",
    ] {
        assert!(CredentialVariable::try_from(name.to_owned()).is_err());
    }
    for name in [
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "GEMINI_API_KEY",
        "SUBQ_API_KEY",
        "OPENROUTER_API_KEY",
        "DEEPSEEK_API_KEY",
        "EXAMPLE_9_API_KEY",
    ] {
        assert!(CredentialVariable::try_from(name.to_owned()).is_ok());
    }
    assert!(CredentialVariable::try_from(format!("{}_API_KEY", "A".repeat(120))).is_ok());
    assert!(CredentialVariable::try_from(format!("{}_API_KEY", "A".repeat(121))).is_err());
}

#[test]
fn cleartext_is_confined_to_literal_loopback() -> Result<(), url::ParseError> {
    for remote in [
        "http://example.org",
        "http://localhost",
        "https://user@example.org",
        "https://example.org/?token=x",
    ] {
        assert!(check_endpoint(&Url::parse(remote)?).is_err());
    }
    for local in [
        "http://127.0.0.1:5100",
        "http://[::1]:5100",
        "https://example.org",
    ] {
        assert!(check_endpoint(&Url::parse(local)?).is_ok());
    }
    Ok(())
}

#[test]
fn composition_rejects_route_query_before_environment_lookup() -> Result<(), Box<dyn Error>> {
    let config = serde_json::from_str(
        r#"{"provider":"fixture","model":"demo",
        "route":"chat/completions?secret=value","base_url":"http://127.0.0.1/",
        "credential_env":"FIXTURE_API_KEY","selection":{"mode":"explicit"}}"#,
    )?;
    assert!(matches!(open(config), Err(ProviderError::Configuration)));
    Ok(())
}

#[test]
fn missing_icr_material_is_not_explicit() {
    let incomplete = r#"{"provider":"fixture","model":"demo","route":"chat/completions",
        "base_url":"http://127.0.0.1","credential_env":"FIXTURE_API_KEY",
        "selection":{"mode":"icr"}}"#;
    assert!(serde_json::from_str::<ProviderConfig>(incomplete).is_err());
}

#[test]
fn explicit_mode_does_not_ignore_unrecognized_registry_fields() {
    let config = r#"{"provider":"fixture","model":"demo","route":"chat/completions",
        "base_url":"http://127.0.0.1","credential_env":"FIXTURE_API_KEY",
        "selection":{"mode":"explicit"}}"#;
    assert!(serde_json::from_str::<ProviderConfig>(config).is_ok());
    let custom = config.replace(r#""fixture""#, r#""org/custom-provider""#);
    assert!(serde_json::from_str::<ProviderConfig>(&custom).is_ok());
    let extra = config.replace(r#""explicit""#, r#""explicit","registry":"unused""#);
    assert!(serde_json::from_str::<ProviderConfig>(&extra).is_err());
}

#[test]
fn binding_hash_normalizes_origin_and_excludes_credential_rotation() -> Result<(), Box<dyn Error>> {
    let data = r#"{"provider":"fixture","model":"demo","route":"chat/completions",
        "base_url":"https://EXAMPLE.org:443/v1/","credential_env":"FIXTURE_API_KEY",
        "selection":{"mode":"explicit"}}"#;
    let mut config: ProviderConfig = serde_json::from_str(data)?;
    config.selection.verify(&config.provider, &config.model)?;
    let original = config.binding_fingerprint();
    config.credential_env = CredentialVariable::try_from("ROTATED_API_KEY".to_owned())?;
    config.base_url = Url::parse("https://example.org/v1")?;
    assert_eq!(original, config.binding_fingerprint());
    config.route = "other/route".to_owned();
    assert_ne!(original, config.binding_fingerprint());
    Ok(())
}
