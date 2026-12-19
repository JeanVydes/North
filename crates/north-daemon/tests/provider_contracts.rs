//! Public provider configuration and Norte SDK composition contracts.

use norte::{
    GenerationCapabilities, GenerationSupport, Message, Modality, Model, ModelRequest,
    SupportedParam,
    http::{
        AuthScheme, BodyStream, Headers, HttpHead, HttpRequest, HttpResponse, HttpTransport,
        MaxTokensField, Quirk, ServiceBinding, VendorProfile, port::TransportFuture,
    },
    openai::{OpenAiChat, presets},
};
use north_daemon::ProviderConfig;
use std::sync::{Arc, Mutex};

fn provider_config(deployments: &str, bindings: &str) -> String {
    format!(
        r#"{{"registry":{{"path":"registry","digest":"{}"}},"activation_limit":1,
        "deployments":{deployments},"bindings":{bindings}}}"#,
        "0".repeat(64)
    )
}

#[test]
fn public_provider_configuration_rejects_unknown_modes_and_credential_names() {
    let valid = provider_config(
        r#"{"lane":{"service":"https://api.example.org/v1","authority":"lane",
        "authentication":{"scheme":"none"}}}"#,
        "{}",
    );
    assert!(serde_json::from_str::<ProviderConfig>(&valid).is_ok());

    let unknown_mode = valid.replace(
        r#""bindings":{}"#,
        r#""bindings":{},"selection":{"mode":"explicit"}"#,
    );
    assert!(serde_json::from_str::<ProviderConfig>(&unknown_mode).is_err());

    for name in ["PATH", "bad_API_KEY", "NORTH_PROVIDER_KEY"] {
        let deployments = format!(
            r#"{{"lane":{{"service":"https://api.example.org/v1","authority":"lane",
            "authentication":{{"scheme":"bearer"}},"credential_env":"{name}"}}}}"#
        );
        let config = provider_config(&deployments, "{}");
        assert!(serde_json::from_str::<ProviderConfig>(&config).is_err());
    }

    let deployments = r#"{"lane":{"service":"https://api.example.org/v1","authority":"lane",
    "authentication":{"scheme":"none"}}}"#;
    let bindings = r#"{"fast":{"offering":"openai/gpt-6.3-astra",
    "surface":"openai/chat-completions","deployment":"lane","mode":"icr"}}"#;
    assert!(
        serde_json::from_str::<ProviderConfig>(&provider_config(deployments, bindings)).is_err()
    );
}

#[test]
fn sdk_route_composition_preserves_the_service_prefix() -> Result<(), Box<dyn std::error::Error>> {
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

const SSE: &str = concat!(
    "data: {\"id\":\"fixture\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"demo\",",
    "\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"ok\"},\"finish_reason\":null}]}\n\n",
    "data: {\"id\":\"fixture\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"demo\",",
    "\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
    "data: [DONE]\n\n",
);

struct Capture(Arc<Mutex<Option<HttpRequest>>>);

impl HttpTransport for Capture {
    fn send(&self, request: HttpRequest) -> TransportFuture<'_> {
        let Ok(mut captured) = self.0.lock() else {
            return Box::pin(async {
                Err(norte::Error::InvalidInput(
                    "fixture capture lock poisoned".into(),
                ))
            });
        };
        *captured = Some(request);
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

async fn encoded(quirk: Option<Quirk>) -> Result<String, Box<dyn std::error::Error>> {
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
        .generation(
            GenerationSupport::builder()
                .supported(SupportedParam::MaxOutputTokens)
                .build(),
        )
        .max_output(128)
        .build()?;
    let model = OpenAiChat::new(binding, capabilities)?;
    let mut request = ModelRequest::new(model.reference().clone(), vec![Message::user("hi")]);
    request.params.max_output_tokens = Some(64);
    let _ = model.stream(request).await;
    let request = captured
        .lock()
        .map_err(|_| "fixture capture lock poisoned")?
        .take()
        .ok_or("no request")?;
    let norte::http::Body::Bytes { bytes, .. } = &request.body else {
        return Err("unexpected body".into());
    };
    Ok(std::str::from_utf8(bytes)?.to_owned())
}

#[tokio::test]
async fn sdk_quirk_selects_the_matching_maximum_tokens_field()
-> Result<(), Box<dyn std::error::Error>> {
    let plain = encoded(None).await?;
    assert!(plain.contains("\"max_tokens\":64"), "{plain}");
    let renamed = encoded(Some(Quirk::MaxTokensField(
        MaxTokensField::MaxCompletionTokens,
    )))
    .await?;
    assert!(
        renamed.contains("\"max_completion_tokens\":64"),
        "{renamed}"
    );
    assert!(!renamed.contains("\"max_tokens\""), "{renamed}");
    Ok(())
}
