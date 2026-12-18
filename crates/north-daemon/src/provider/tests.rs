//! Admission-time configuration failures must not open a connection.

use super::{
    ProviderConfig, ProviderError, authority::Deployment, check_endpoint, is_service_route,
    wire::Adapter,
};
use norte::{
    CacheMechanism, GenerationCapabilities, GenerationSupport, Message, Modality, Model, ModelId,
    ModelRef, ModelRequest, ProviderId, SupportedParam,
    http::{
        AuthScheme, BodyStream, Headers, HttpHead, HttpRequest, HttpResponse, HttpTransport,
        MaxTokensField, Quirk, ServiceBinding, VendorProfile, port::TransportFuture,
    },
    openai::{OpenAiChat, presets},
};
use std::{
    error::Error,
    sync::{Arc, Mutex},
};
use url::Url;

fn deployment(document: &str) -> Result<Deployment, serde_json::Error> {
    serde_json::from_str(document)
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
fn unknown_configuration_fields_are_rejected() {
    let grant = deployment(
        r#"{"service":"https://api.example.org/v1","authority":"lane-a",
        "authentication":{"scheme":"bearer"},"credential_env":"OPENAI_API_KEY",
        "mode":"explicit"}"#,
    );
    assert!(grant.is_err());
    let config: Result<ProviderConfig, _> = serde_json::from_str(
        r#"{"registry":{"path":"/tmp/registry","digest":"0000000000000000000000000000000000000000000000000000000000000000"},
        "activation_limit":1,"deployments":{},"bindings":{},"selection":{"mode":"explicit"}}"#,
    );
    assert!(config.is_err());
}

#[test]
fn the_composition_has_one_binding_path_without_a_public_mode() -> Result<(), Box<dyn Error>> {
    let config: ProviderConfig = serde_json::from_str(
        r#"{"registry":{"path":"/tmp/registry","digest":"0000000000000000000000000000000000000000000000000000000000000000"},
        "activation_limit":2,
        "deployments":{"lane-a":{"service":"https://api.example.org/v1","authority":"lane-a",
            "authentication":{"scheme":"bearer"},"credential_env":"OPENAI_API_KEY"}},
        "bindings":{"fast":{"offering":"openai/gpt-6.3-astra","surface":"openai/chat-completions",
            "deployment":"lane-a"}}}"#,
    )?;
    assert_eq!(config.bindings.len(), 1);
    assert_eq!(config.deployments.len(), 1);
    let with_mode = serde_json::from_str::<ProviderConfig>(
        r#"{"registry":{"path":"/tmp/registry","digest":"0000000000000000000000000000000000000000000000000000000000000000"},
        "activation_limit":1,"deployments":{},
        "bindings":{"fast":{"offering":"openai/gpt-6.3-astra","surface":"openai/chat-completions",
            "deployment":"lane-a","mode":"icr"}}}"#,
    );
    assert!(with_mode.is_err());
    Ok(())
}

const SSE: &str = concat!(
    "data: {\"id\":\"fixture\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"demo\",",
    "\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"ok\"},\"finish_reason\":null}]}\n\n",
    "data: {\"id\":\"fixture\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"demo\",",
    "\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
    "data: [DONE]\n\n",
);

/// Answers once with a recorded stream and keeps the exact outgoing request.
struct Capture(Arc<Mutex<Option<HttpRequest>>>);

impl HttpTransport for Capture {
    fn send(&self, request: HttpRequest) -> TransportFuture<'_> {
        *self.0.lock().expect("capture lock") = Some(request);
        Box::pin(async {
            let body: BodyStream = Box::pin(futures_util::stream::once(async {
                Ok(SSE.as_bytes().to_vec().into())
            }));
            Ok(HttpResponse {
                head: HttpHead {
                    status: 200,
                    request_id: None,
                    retry_count: 0,
                    headers: Headers::new(),
                },
                body,
            })
        })
    }
}

async fn encoded(quirk: Option<Quirk>, param: SupportedParam) -> Result<String, Box<dyn Error>> {
    let captured = Arc::new(Mutex::new(None));
    let transport = Arc::new(Capture(captured.clone()));
    let mut builder = VendorProfile::builder()
        .preset(presets::chat()?)
        .base_url("http://127.0.0.1:1/")
        .auth(AuthScheme::bearer("fixture-only"));
    if let Some(quirk) = quirk {
        builder = builder.quirk(quirk);
    }
    let binding = ServiceBinding::builder(builder.build()?)
        .transport(transport)
        .build()?
        .bind_model("demo")?;
    let capabilities = GenerationCapabilities::builder()
        .input(Modality::Text)
        .output(Modality::Text)
        .generation(GenerationSupport::builder().supported(param).build())
        .max_output(128)
        .build()?;
    let model = OpenAiChat::new(binding, capabilities)?;
    let mut request = ModelRequest::new(model.reference().clone(), vec![Message::user("hi")]);
    request.params.max_output_tokens = Some(64);
    let _ = model.stream(request).await;
    let request = captured
        .lock()
        .expect("capture lock")
        .take()
        .ok_or("no request")?;
    let norte::http::Body::Bytes { bytes, .. } = &request.body else {
        return Err("unexpected body".into());
    };
    Ok(std::str::from_utf8(bytes)?.to_owned())
}

#[tokio::test]
async fn an_applicable_quirk_changes_the_encoded_request() -> Result<(), Box<dyn Error>> {
    let plain = encoded(None, SupportedParam::MaxOutputTokens).await?;
    assert!(plain.contains("\"max_tokens\":64"), "{plain}");
    let renamed = encoded(
        Some(Quirk::MaxTokensField(MaxTokensField::MaxCompletionTokens)),
        SupportedParam::MaxOutputTokens,
    )
    .await?;
    assert!(
        renamed.contains("\"max_completion_tokens\":64"),
        "{renamed}"
    );
    assert!(!renamed.contains("\"max_tokens\""), "{renamed}");
    Ok(())
}

#[test]
fn adapters_declare_the_quirks_they_implement() {
    assert!(Adapter::Chat.supports(&Quirk::MaxTokensField(MaxTokensField::MaxTokens)));
    assert!(!Adapter::Responses.supports(&Quirk::MaxTokensField(MaxTokensField::MaxTokens)));
}

#[test]
fn service_base_and_route_compose_without_losing_prefixes() -> Result<(), Box<dyn Error>> {
    for base in ["https://api.example.org/v1", "https://api.example.org/v1/"] {
        let profile = VendorProfile::builder()
            .preset(presets::chat()?)
            .base_url(base)
            .auth(AuthScheme::bearer("fixture-only"))
            .build()?;
        assert_eq!(
            profile.endpoint("chat/completions")?.as_str(),
            "https://api.example.org/v1/chat/completions",
            "{base}"
        );
    }
    Ok(())
}

struct Recording {
    reference: ModelRef,
    capabilities: GenerationCapabilities,
    seen: Arc<Mutex<Option<ModelRequest>>>,
}

#[async_trait::async_trait]
impl Model for Recording {
    fn reference(&self) -> &ModelRef {
        &self.reference
    }
    fn capabilities(&self) -> &GenerationCapabilities {
        &self.capabilities
    }
    fn continuity(&self) -> &dyn norte::ContinuityAdapter {
        &norte_core::no_continuity::NoContinuity
    }
    async fn stream(&self, request: ModelRequest) -> norte::Result<norte::ModelStream> {
        *self.seen.lock().expect("record lock") = Some(request);
        Ok(Box::pin(futures_util::stream::empty()))
    }
}

fn recording(
    capabilities: &GenerationCapabilities,
    grant: &std::collections::BTreeSet<CacheMechanism>,
) -> (super::granted::Granted, Arc<Mutex<Option<ModelRequest>>>) {
    let seen = Arc::new(Mutex::new(None));
    let model = super::granted::Granted::new(
        Arc::new(Recording {
            reference: ModelRef::new(
                ProviderId::new("fixture").expect("provider"),
                ModelId::new("demo").expect("model"),
            ),
            capabilities: capabilities.clone(),
            seen: seen.clone(),
        }),
        capabilities,
        grant,
    );
    (model, seen)
}

#[tokio::test]
async fn the_grant_admits_only_fields_covered_by_the_binding() {
    let plain = GenerationCapabilities::builder()
        .input(Modality::Text)
        .output(Modality::Text)
        .build()
        .expect("capabilities");
    let explicit = std::collections::BTreeSet::from([CacheMechanism::Explicit]);
    let (model, seen) = recording(&plain, &explicit);
    let fresh = || ModelRequest::new(model.reference().clone(), vec![Message::user("hi")]);
    let mut cached = fresh();
    cached.cache_boundaries = vec![1];
    assert!(model.stream(cached).await.is_err());
    assert!(seen.lock().expect("record lock").is_none());
    let mut extended = fresh();
    extended.extensions.insert(
        norte::VendorExtensionKey::new(
            norte::WireFamily::new(norte::openai::WIRE_CHAT).expect("wire"),
            "extra.body",
        )
        .expect("key"),
        serde_json::from_str(r#"{"x":1}"#).expect("value"),
    );
    assert!(model.stream(extended).await.is_err());
    assert!(seen.lock().expect("record lock").is_none());
    assert!(model.stream(fresh()).await.is_ok());
    assert!(seen.lock().expect("record lock").is_some());

    let caching = GenerationCapabilities::builder()
        .input(Modality::Text)
        .output(Modality::Text)
        .cache_mechanism(CacheMechanism::Explicit)
        .build()
        .expect("caching capabilities");
    let (model, seen) = recording(&caching, &explicit);
    let mut cached = ModelRequest::new(model.reference().clone(), vec![Message::user("hi")]);
    cached.cache_boundaries = vec![1];
    assert!(model.stream(cached).await.is_ok());
    assert!(seen.lock().expect("record lock").is_some());

    // Capability without authority is still a refusal.
    let (model, seen) = recording(&caching, &std::collections::BTreeSet::new());
    let mut cached = ModelRequest::new(model.reference().clone(), vec![Message::user("hi")]);
    cached.cache_boundaries = vec![1];
    assert!(model.stream(cached).await.is_err());
    assert!(seen.lock().expect("record lock").is_none());
}

#[test]
fn declared_capabilities_complete_only_absent_properties() -> Result<(), Box<dyn Error>> {
    use super::evidence::EvidenceError;
    let text = GenerationCapabilities::builder()
        .input(Modality::Text)
        .output(Modality::Text)
        .max_context(10)
        .build()?;
    let richer = GenerationCapabilities::builder()
        .input(Modality::Text)
        .output(Modality::Text)
        .max_context(10)
        .max_output(5)
        .build()?;
    let none = super::projection::Negatives::default();
    let merged = super::merge_caps(&text, &richer, &none)?;
    assert_eq!(merged.max_context(), Some(10));
    assert_eq!(merged.max_output(), Some(5));
    let conflicting = GenerationCapabilities::builder()
        .input(Modality::Text)
        .output(Modality::Text)
        .max_context(99)
        .build()?;
    assert!(matches!(
        super::merge_caps(&text, &conflicting, &none),
        Err(EvidenceError::Disputed)
    ));
    let empty = GenerationCapabilities::builder().build()?;
    assert!(matches!(
        super::require_text(&empty),
        Err(EvidenceError::Unsupported)
    ));
    super::merge_caps(&empty, &text, &none)?;
    // An established negative refuses the same element from a declaration,
    // while unknown elements still complete per element.
    let mut refused = super::projection::Negatives::default();
    refused.tool_kinds.insert(norte::ToolKind::Function);
    let with_tools = GenerationCapabilities::builder()
        .input(Modality::Text)
        .output(Modality::Text)
        .tool_kind(norte::ToolKind::Function)
        .max_output(7)
        .build()?;
    assert!(matches!(
        super::merge_caps(&empty, &with_tools, &refused),
        Err(EvidenceError::Disputed)
    ));
    let completed = super::merge_caps(&empty, &with_tools, &none)?;
    assert_eq!(completed.max_output(), Some(7));
    assert!(completed.tool_kinds().contains(&norte::ToolKind::Function));
    super::require_text(&completed)?;
    Ok(())
}
