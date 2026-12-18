use super::*;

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
fn only_static_service_relative_routes_are_materialized() {
    for route in ["chat/completions", "v1/responses", "models/gpt-6"] {
        assert!(is_service_route(route), "{route}");
    }
    for route in [
        "", "/chat", "a//b", "a/./b", "a/../b", "a?x=1", "a%2Fb", "a b", "a:b",
    ] {
        assert!(!is_service_route(route), "{route}");
    }
}

#[test]
fn a_deployment_commits_to_the_evidenced_service() -> Result<(), Box<dyn Error>> {
    let grant = deployment(
        r#"{"service":"https://api.example.org/v1","authority":"lane-a",
        "authentication":{"scheme":"bearer"},"credential_env":"OPENAI_API_KEY"}"#,
    )?;
    let evidenced = Url::parse("https://api.example.org/v1/")?;
    assert_eq!(
        grant.destination(&evidenced)?.as_str(),
        "https://api.example.org/v1"
    );
    let elsewhere = Url::parse("https://api.example.org/v2")?;
    assert!(matches!(
        grant.destination(&elsewhere),
        Err(ProviderError::Deployment)
    ));
    Ok(())
}

#[test]
fn a_proxy_is_a_separate_transport_grant() -> Result<(), Box<dyn Error>> {
    let grant = deployment(
        r#"{"service":"https://api.example.org/v1","proxy":"http://127.0.0.1:8080/v1",
        "authority":"lane-a","authentication":{"scheme":"bearer"},
        "credential_env":"OPENAI_API_KEY"}"#,
    )?;
    let evidenced = Url::parse("https://api.example.org/v1")?;
    assert_eq!(
        grant.destination(&evidenced)?.as_str(),
        "http://127.0.0.1:8080/v1"
    );
    let cleartext = deployment(
        r#"{"service":"https://api.example.org/v1","proxy":"http://example.org",
        "authority":"lane-a","authentication":{"scheme":"bearer"},
        "credential_env":"OPENAI_API_KEY"}"#,
    )?;
    assert!(matches!(
        cleartext.destination(&evidenced),
        Err(ProviderError::Configuration)
    ));
    let credentialed = deployment(
        r#"{"service":"https://api.example.org/v1","proxy":"http://127.0.0.1:8080/v1?key=x",
        "authority":"lane-a","authentication":{"scheme":"bearer"},
        "credential_env":"OPENAI_API_KEY"}"#,
    )?;
    assert!(matches!(
        credentialed.destination(&evidenced),
        Err(ProviderError::Configuration)
    ));
    Ok(())
}

#[test]
fn authentication_mechanisms_are_admitted_or_rejected_explicitly() -> Result<(), Box<dyn Error>> {
    let base = r#""service":"https://api.example.org/v1","authority":"lane-a""#;
    let supported = [
        (
            r#"{"scheme":"bearer"},"credential_env":"OPENAI_API_KEY""#,
            true,
        ),
        (
            r#"{"scheme":"header","name":"x-api-key"},"credential_env":"OPENAI_API_KEY""#,
            true,
        ),
        (
            r#"{"scheme":"header","name":"Ocp-Apim-Subscription-Key"},"credential_env":"OPENAI_API_KEY""#,
            true,
        ),
        (r#"{"scheme":"none"}"#, true),
    ];
    for (auth, accepted) in supported {
        let document = format!("{{{base},\"authentication\":{auth}}}");
        assert_eq!(deployment(&document).is_ok(), accepted, "{document}");
    }
    let rejected = [
        r#"{"scheme":"query","name":"key"},"credential_env":"OPENAI_API_KEY""#,
        r#"{"scheme":"aws_sig_v4","service":"bedrock","region":"us-east-1"},"credential_env":"OPENAI_API_KEY""#,
    ];
    for auth in rejected {
        let document = format!("{{{base},\"authentication\":{auth}}}");
        let grant = deployment(&document)?;
        let evidenced = Url::parse("https://api.example.org/v1")?;
        assert!(
            matches!(
                grant.destination(&evidenced),
                Err(ProviderError::Authentication)
            ),
            "{document}"
        );
        assert!(grant.credential().is_err(), "{document}");
    }
    Ok(())
}

#[test]
fn credential_references_are_mandatory_only_for_credentialed_schemes() -> Result<(), Box<dyn Error>>
{
    let evidenced = Url::parse("https://api.example.org/v1")?;
    let base = r#""service":"https://api.example.org/v1","authority":"lane-a""#;
    let absent = deployment(&format!(
        r#"{{{base},"authentication":{{"scheme":"bearer"}}}}"#
    ))?;
    assert!(matches!(
        absent.destination(&evidenced),
        Err(ProviderError::Configuration)
    ));
    let contradictory = deployment(&format!(
        r#"{{{base},"authentication":{{"scheme":"none"}},"credential_env":"OPENAI_API_KEY"}}"#
    ))?;
    assert!(matches!(
        contradictory.destination(&evidenced),
        Err(ProviderError::Configuration)
    ));
    let anon = deployment(&format!(
        r#"{{{base},"authentication":{{"scheme":"none"}}}}"#
    ))?;
    assert!(matches!(anon.credential(), Ok(AuthScheme::None)));
    let unavailable = deployment(&format!(
        r#"{{{base},"authentication":{{"scheme":"bearer"}},"credential_env":"TEST_ABSENT_API_KEY"}}"#
    ))?;
    assert!(matches!(
        unavailable.credential(),
        Err(ProviderError::Credential)
    ));
    Ok(())
}

#[test]
fn declared_only_is_admitted_for_known_and_unknown_services() -> Result<(), Box<dyn Error>> {
    use super::super::evidence::{Origin, Selector};
    let host = String::from_utf8(
        std::process::Command::new("rustc")
            .arg("-vV")
            .output()?
            .stdout,
    )?
    .lines()
    .find_map(|l| l.strip_prefix("host: "))
    .ok_or("host")?
    .to_owned();
    let out = std::process::Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--frozen",
            "--filter-platform",
            &host,
        ])
        .output()?;
    assert!(out.status.success());
    #[derive(serde::Deserialize)]
    struct Meta {
        packages: Vec<Pkg>,
    }
    #[derive(serde::Deserialize)]
    struct Pkg {
        name: String,
        manifest_path: std::path::PathBuf,
    }
    let meta: Meta = serde_json::from_slice(&out.stdout)?;
    let pkg = meta
        .packages
        .into_iter()
        .find(|p| p.name == "icr")
        .ok_or("icr")?;
    let path = pkg
        .manifest_path
        .ancestors()
        .nth(3)
        .ok_or("icr layout")?
        .join("registry");
    let registry = icr::Registry::load(&path)?;

    // Equal coordinates to a registry offering do not prove deployment
    // identity: a complete custom declaration is admitted on its own.
    let known: Selector = serde_json::from_value(serde_json::json!({
        "deployment": "upstream",
        "declared": {
            "provider": "openai",
            "wire": "openai.chat",
            "model": "gpt-6.3-astra",
            "route": "chat/completions",
            "capabilities": {"modalities":{"input":{"text":{}},"output":["text"]}}
        }
    }))?;
    let selection = known.resolve(&registry, "2026-06-01T00:00:00Z".parse()?)?;
    assert!(matches!(selection.origin, Origin::Declared(_)));

    let unknown: Selector = serde_json::from_value(serde_json::json!({
        "deployment": "upstream",
        "declared": {
            "provider": "local",
            "wire": "openai.chat",
            "model": "private-model",
            "route": "chat/completions",
            "capabilities": {"modalities":{"input":{"text":{}},"output":["text"]}}
        }
    }))?;
    let selection = unknown.resolve(&registry, "2026-06-01T00:00:00Z".parse()?)?;
    assert!(matches!(selection.origin, Origin::Declared(_)));
    Ok(())
}
