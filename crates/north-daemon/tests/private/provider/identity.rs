//! Private executable-identity fingerprint unit tests.

//! The binding fingerprint commits the effective executable identity only.

use super::super::{ExecutableIdentity, fingerprint};
use super::*;
use norte::{
    CacheMechanism, WireFamily,
    http::{AuthRequirement, Quirks},
};
use std::collections::BTreeSet;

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

/// One effective identity under test, with the values a case may vary.
#[derive(Clone, Copy)]
struct Effective<'a> {
    provider: &'a ProviderId,
    model: &'a ModelId,
    wire: &'a WireFamily,
    service: &'a Url,
    route: &'a str,
    authority: &'a str,
    authentication: &'a AuthRequirement,
    capabilities: &'a GenerationCapabilities,
    quirks: &'a Quirks,
    cache_grant: &'a BTreeSet<CacheMechanism>,
}

impl Effective<'_> {
    fn stamp(&self) -> [u8; 32] {
        fingerprint(&ExecutableIdentity {
            version: "north/executable-generation/v2",
            provider: self.provider,
            wire: self.wire,
            model: self.model,
            service: self.service,
            destination: self.service,
            route: self.route,
            authority: self.authority,
            authentication: self.authentication,
            capabilities: self.capabilities,
            quirks: self.quirks,
            cache_grant: self.cache_grant,
        })
        .expect("fingerprint")
    }
}

#[test]
fn equivalent_effective_contracts_share_one_fingerprint() {
    let (registry_provider, registry_model, registry_wire, registry_service) =
        (id("openai"), model_id("gpt-6"), wire(), service());
    let (registry_auth, registry_caps, registry_quirks, registry_cache) = (
        AuthRequirement::None,
        capabilities(1024),
        Quirks::new(),
        BTreeSet::new(),
    );
    let registry = Effective {
        provider: &registry_provider,
        model: &registry_model,
        wire: &registry_wire,
        service: &registry_service,
        route: "chat/completions",
        authority: "lane-a",
        authentication: &registry_auth,
        capabilities: &registry_caps,
        quirks: &registry_quirks,
        cache_grant: &registry_cache,
    };

    let (operator_provider, operator_model, operator_wire, operator_service) =
        (id("openai"), model_id("gpt-6"), wire(), service());
    let (operator_auth, operator_caps, operator_quirks, operator_cache) = (
        AuthRequirement::None,
        capabilities(1024),
        Quirks::new(),
        BTreeSet::new(),
    );
    let operator = Effective {
        provider: &operator_provider,
        model: &operator_model,
        wire: &operator_wire,
        service: &operator_service,
        route: "chat/completions",
        authority: "lane-a",
        authentication: &operator_auth,
        capabilities: &operator_caps,
        quirks: &operator_quirks,
        cache_grant: &operator_cache,
    };
    assert_eq!(registry.stamp(), operator.stamp());
}

#[test]
fn identity_fields_change_the_fingerprint() {
    let (provider, model, wire, service) = (id("openai"), model_id("gpt-6"), wire(), service());
    let (auth, caps, quirks, cache_grant) = (
        AuthRequirement::None,
        capabilities(1024),
        Quirks::new(),
        BTreeSet::new(),
    );
    let base = Effective {
        provider: &provider,
        model: &model,
        wire: &wire,
        service: &service,
        route: "chat/completions",
        authority: "lane-a",
        authentication: &auth,
        capabilities: &caps,
        quirks: &quirks,
        cache_grant: &cache_grant,
    };
    let reference = base.stamp();

    let other_provider = id("anthropic");
    let other_model = model_id("gpt-6-mini");
    let other_wire = WireFamily::new("openai.responses").expect("wire");
    let other_service = Url::parse("https://api.example.org/v2").expect("url");
    for changed in [
        Effective {
            provider: &other_provider,
            ..base
        },
        Effective {
            model: &other_model,
            ..base
        },
        Effective {
            wire: &other_wire,
            ..base
        },
        Effective {
            service: &other_service,
            ..base
        },
    ] {
        assert_ne!(reference, changed.stamp());
    }
}

#[test]
fn authorization_and_capability_fields_change_the_fingerprint() {
    let (provider, model, wire, service) = (id("openai"), model_id("gpt-6"), wire(), service());
    let (auth, caps, quirks, cache_grant) = (
        AuthRequirement::None,
        capabilities(1024),
        Quirks::new(),
        BTreeSet::new(),
    );
    let base = Effective {
        provider: &provider,
        model: &model,
        wire: &wire,
        service: &service,
        route: "chat/completions",
        authority: "lane-a",
        authentication: &auth,
        capabilities: &caps,
        quirks: &quirks,
        cache_grant: &cache_grant,
    };
    let reference = base.stamp();

    let other_caps = capabilities(2048);
    let mut other_quirks = Quirks::new();
    other_quirks.insert(Quirk::StreamUsageMode(
        norte::http::StreamUsageMode::FinalOnly,
    ));
    let bearer = AuthRequirement::Bearer;
    for changed in [
        Effective {
            route: "responses",
            ..base
        },
        Effective {
            authority: "lane-b",
            ..base
        },
        Effective {
            authentication: &bearer,
            ..base
        },
        Effective {
            capabilities: &other_caps,
            ..base
        },
        Effective {
            quirks: &other_quirks,
            ..base
        },
    ] {
        assert_ne!(reference, changed.stamp());
    }
}

#[test]
fn identifiers_with_separators_stay_independent() {
    // A provider and a model may both contain '/', so the pair is committed
    // as two independent fields rather than through a concatenated string.
    let provider = id("gateway/regional");
    let model = model_id("org/model/v2");
    let (wire, service, auth, caps, quirks, cache_grant) = (
        wire(),
        service(),
        AuthRequirement::None,
        capabilities(1024),
        Quirks::new(),
        BTreeSet::new(),
    );
    let base = Effective {
        provider: &provider,
        model: &model,
        wire: &wire,
        service: &service,
        route: "chat/completions",
        authority: "lane-a",
        authentication: &auth,
        capabilities: &caps,
        quirks: &quirks,
        cache_grant: &cache_grant,
    };
    let swapped_provider = id("gateway");
    let swapped_model = model_id("regional/org/model/v2");
    let swapped = Effective {
        provider: &swapped_provider,
        model: &swapped_model,
        ..base
    };
    assert_ne!(base.stamp(), swapped.stamp());
}

#[test]
fn credentials_are_not_part_of_the_identity() {
    // Authentication *requirement* is committed; credential material is not
    // even representable in the identity, so two deployments differing only
    // in secret share a fingerprint.
    let (provider, model, wire, service) = (id("openai"), model_id("gpt-6"), wire(), service());
    let (caps, quirks, bearer, cache_grant) = (
        capabilities(1024),
        Quirks::new(),
        AuthRequirement::Bearer,
        BTreeSet::new(),
    );
    let first = Effective {
        provider: &provider,
        model: &model,
        wire: &wire,
        service: &service,
        route: "chat/completions",
        authority: "lane-a",
        authentication: &bearer,
        capabilities: &caps,
        quirks: &quirks,
        cache_grant: &cache_grant,
    };
    let second = Effective {
        provider: &provider,
        model: &model,
        wire: &wire,
        service: &service,
        route: "chat/completions",
        authority: "lane-a",
        authentication: &bearer,
        capabilities: &caps,
        quirks: &quirks,
        cache_grant: &cache_grant,
    };
    assert_eq!(first.stamp(), second.stamp());
}
