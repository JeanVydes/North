//! The binding fingerprint commits the effective executable identity only.

use super::super::{ExecutableIdentity, fingerprint};
use super::*;
use norte::{
    WireFamily,
    http::{AuthRequirement, Quirks},
};

fn id(value: &str) -> ProviderId {
    ProviderId::new(value).expect("provider")
}

fn model_id(value: &str) -> ModelId {
    ModelId::new(value).expect("model")
}

fn wire() -> WireFamily {
    WireFamily::new("openai.chat").expect("wire")
}

fn service() -> Url {
    Url::parse("https://api.example.org/v1").expect("url")
}

fn capabilities(max_output: u64) -> GenerationCapabilities {
    GenerationCapabilities::builder()
        .input(Modality::Text)
        .output(Modality::Text)
        .max_output(max_output)
        .build()
        .expect("capabilities")
}

fn quirks() -> Quirks {
    Quirks::new()
}

fn identity<'a>(
    provider: &'a ProviderId,
    model: &'a ModelId,
    wire: &'a WireFamily,
    service: &'a Url,
    route: &'a str,
    authority: &'a str,
    authentication: &'a AuthRequirement,
    caps: &'a GenerationCapabilities,
    quirks: &'a Quirks,
) -> ExecutableIdentity<'a> {
    ExecutableIdentity {
        version: "north/executable-generation/v2",
        provider,
        wire,
        model,
        service,
        route,
        authority,
        authentication,
        capabilities: caps,
        quirks,
    }
}

fn stamp(value: &ExecutableIdentity<'_>) -> [u8; 32] {
    fingerprint(value).expect("fingerprint")
}

#[test]
fn equivalent_effective_contracts_share_one_fingerprint() {
    let (provider, model, wire, service) = (id("openai"), model_id("gpt-6"), wire(), service());
    let (auth, caps, quirks) = (AuthRequirement::None, capabilities(1024), quirks());
    let first = identity(
        &provider,
        &model,
        &wire,
        &service,
        "chat/completions",
        "lane-a",
        &auth,
        &caps,
        &quirks,
    );
    let same = identity(
        &provider,
        &model,
        &wire,
        &service,
        "chat/completions",
        "lane-a",
        &auth,
        &caps,
        &quirks,
    );
    assert_eq!(stamp(&first), stamp(&same));
}

#[test]
fn every_semantically_relevant_property_changes_the_fingerprint() {
    let (provider, model, wire, service) = (id("openai"), model_id("gpt-6"), wire(), service());
    let (auth, caps, quirks) = (AuthRequirement::None, capabilities(1024), quirks());
    let base = identity(
        &provider,
        &model,
        &wire,
        &service,
        "chat/completions",
        "lane-a",
        &auth,
        &caps,
        &quirks,
    );
    let reference = stamp(&base);

    let other_provider = id("anthropic");
    let other_model = model_id("gpt-6-mini");
    let other_wire = WireFamily::new("openai.responses").expect("wire");
    let other_service = Url::parse("https://api.example.org/v2").expect("url");
    let other_caps = capabilities(2048);
    let mut other_quirks = Quirks::new();
    other_quirks.insert(Quirk::StreamUsageMode(
        norte::http::StreamUsageMode::FinalOnly,
    ));
    let bearer = AuthRequirement::Bearer;

    for changed in [
        stamp(&identity(
            &other_provider,
            &model,
            &wire,
            &service,
            "chat/completions",
            "lane-a",
            &auth,
            &caps,
            &quirks,
        )),
        stamp(&identity(
            &provider,
            &other_model,
            &wire,
            &service,
            "chat/completions",
            "lane-a",
            &auth,
            &caps,
            &quirks,
        )),
        stamp(&identity(
            &provider,
            &model,
            &other_wire,
            &service,
            "chat/completions",
            "lane-a",
            &auth,
            &caps,
            &quirks,
        )),
        stamp(&identity(
            &provider,
            &model,
            &wire,
            &other_service,
            "chat/completions",
            "lane-a",
            &auth,
            &caps,
            &quirks,
        )),
        stamp(&identity(
            &provider,
            &model,
            &wire,
            &service,
            "responses",
            "lane-a",
            &auth,
            &caps,
            &quirks,
        )),
        stamp(&identity(
            &provider,
            &model,
            &wire,
            &service,
            "chat/completions",
            "lane-b",
            &auth,
            &caps,
            &quirks,
        )),
        stamp(&identity(
            &provider,
            &model,
            &wire,
            &service,
            "chat/completions",
            "lane-a",
            &bearer,
            &caps,
            &quirks,
        )),
        stamp(&identity(
            &provider,
            &model,
            &wire,
            &service,
            "chat/completions",
            "lane-a",
            &auth,
            &other_caps,
            &quirks,
        )),
        stamp(&identity(
            &provider,
            &model,
            &wire,
            &service,
            "chat/completions",
            "lane-a",
            &auth,
            &caps,
            &other_quirks,
        )),
    ] {
        assert_ne!(reference, changed);
    }
}

#[test]
fn identifiers_with_separators_stay_independent() {
    // A provider and a model may both contain '/', so the pair is committed
    // as two independent fields rather than through a concatenated string.
    let provider = id("gateway/regional");
    let model = model_id("org/model/v2");
    let wire = wire();
    let service = service();
    let auth = AuthRequirement::None;
    let caps = capabilities(1024);
    let quirks = quirks();
    let base = stamp(&identity(
        &provider,
        &model,
        &wire,
        &service,
        "chat/completions",
        "lane-a",
        &auth,
        &caps,
        &quirks,
    ));
    let swapped_provider = id("gateway");
    let swapped_model = model_id("regional/org/model/v2");
    let swapped = stamp(&identity(
        &swapped_provider,
        &swapped_model,
        &wire,
        &service,
        "chat/completions",
        "lane-a",
        &auth,
        &caps,
        &quirks,
    ));
    assert_ne!(base, swapped);
}

#[test]
fn credentials_are_not_part_of_the_identity() {
    // Authentication *requirement* is committed; credential material is not
    // even representable in the identity, so two deployments differing only
    // in secret share a fingerprint.
    let (provider, model, wire, service) = (id("openai"), model_id("gpt-6"), wire(), service());
    let caps = capabilities(1024);
    let quirks = quirks();
    let bearer = AuthRequirement::Bearer;
    let first = stamp(&identity(
        &provider,
        &model,
        &wire,
        &service,
        "chat/completions",
        "lane-a",
        &bearer,
        &caps,
        &quirks,
    ));
    let second = stamp(&identity(
        &provider,
        &model,
        &wire,
        &service,
        "chat/completions",
        "lane-a",
        &bearer,
        &caps,
        &quirks,
    ));
    assert_eq!(first, second);
}
