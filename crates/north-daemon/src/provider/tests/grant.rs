use super::*;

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
) -> (
    super::super::granted::Granted,
    Arc<Mutex<Option<ModelRequest>>>,
) {
    let seen = Arc::new(Mutex::new(None));
    let model = super::super::granted::Granted::new(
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
    use super::super::evidence::EvidenceError;
    let text = GenerationCapabilities::builder()
        .input(Modality::Text)
        .output(Modality::Text)
        .max_context(10)
        .build()?;
    let none = super::super::projection::Negatives::default();
    let richer_declared = super::super::evidence::PartialCapabilities {
        modalities: None,
        generation: None,
        reasoning: None,
        tool_kinds: None,
        features: None,
        streaming: None,
        structured_output: None,
        cache: None,
        max_context: None,
        max_output: Some(5),
        min_output: None,
    };
    let merged = super::super::reconcile::merge_caps(&text, &richer_declared, &none)?;
    assert_eq!(merged.max_context(), Some(10));
    assert_eq!(merged.max_output(), Some(5));
    let conflicting_declared = super::super::evidence::PartialCapabilities {
        modalities: None,
        generation: None,
        reasoning: None,
        tool_kinds: None,
        features: None,
        streaming: None,
        structured_output: None,
        cache: None,
        max_context: Some(99),
        max_output: None,
        min_output: None,
    };
    let overridden = super::super::reconcile::merge_caps(&text, &conflicting_declared, &none)?;
    assert_eq!(overridden.max_context(), Some(99));
    let empty = GenerationCapabilities::builder().build()?;
    assert!(matches!(
        super::super::reconcile::require_text(&empty),
        Err(EvidenceError::Unsupported)
    ));
    let text_declared = super::super::evidence::PartialCapabilities {
        modalities: None,
        generation: None,
        reasoning: None,
        tool_kinds: None,
        features: None,
        streaming: None,
        structured_output: None,
        cache: None,
        max_context: None,
        max_output: None,
        min_output: None,
    };
    super::super::reconcile::merge_caps(&empty, &text_declared, &none)?;
    // An established negative refuses the same element from a declaration,
    // while unknown elements still complete per element.
    let mut refused = super::super::projection::Negatives::default();
    refused.tool_kinds.insert(norte::ToolKind::Function);
    let with_tools = super::super::evidence::PartialCapabilities {
        modalities: None,
        generation: None,
        reasoning: None,
        tool_kinds: Some(std::collections::BTreeSet::from([
            norte::ToolKind::Function,
        ])),
        features: None,
        streaming: None,
        structured_output: None,
        cache: None,
        max_context: None,
        max_output: Some(7),
        min_output: None,
    };
    let completed = super::super::reconcile::merge_caps(&empty, &with_tools, &refused)?;
    assert_eq!(completed.max_output(), Some(7));
    assert!(completed.tool_kinds().contains(&norte::ToolKind::Function));
    Ok(())
}
