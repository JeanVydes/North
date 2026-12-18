use super::*;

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
