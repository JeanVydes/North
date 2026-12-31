//! Tests for 4-level precedence, policy enforcement, reasoning validation,
//! slash command parsing (including `/fork` and `/rewind` rejection), and completion.

use north_cli::repl::command::{
    CommandParseError, SlashCommand, complete_command, parse_slash_command, suggest_arguments,
};
use north_cli::repl::config::UiConfig;
use north_cli::repl::precedence::{
    CatalogAgent, CatalogBinding, CatalogSnapshot, EffortSpec, ModelSelector, PrecedenceError,
    PrecedenceLayers, ReasoningCapsView, SelectionSource, SessionAgentPolicyView,
    resolve_selection,
};
use std::collections::BTreeSet;

fn fixture_catalog(policy: SessionAgentPolicyView, default_agent: Option<&str>) -> CatalogSnapshot {
    CatalogSnapshot {
        session_policy: policy,
        default_agent: default_agent.map(ToOwned::to_owned),
        default_binding: Some("primary".to_owned()),
        agents: vec![
            CatalogAgent {
                id: "alpha".to_owned(),
                name: "Alpha".to_owned(),
                default_model: None,
                default_reasoning: None,
            },
            CatalogAgent {
                id: "beta".to_owned(),
                name: "Beta".to_owned(),
                default_model: Some(ModelSelector::ProviderModel {
                    provider: "acme/edge".to_owned(),
                    model: "model/b".to_owned(),
                }),
                default_reasoning: Some(EffortSpec::Effort("medium".to_owned())),
            },
        ],
        bindings: vec![
            CatalogBinding {
                alias: "primary".to_owned(),
                provider: "acme/edge".to_owned(),
                model: "model/a".to_owned(),
                is_default: true,
                max_context: Some(128_000),
                input_modalities: vec!["text".to_owned(), "image".to_owned()],
                modality_limits: Vec::new(),
                reasoning: ReasoningCapsView {
                    supported: true,
                    can_disable: false,
                    efforts: vec!["low".to_owned(), "high".to_owned()],
                    default_effort: Some("low".to_owned()),
                    supports_budget: true,
                    max_budget: Some(4096),
                },
            },
            CatalogBinding {
                alias: "alt".to_owned(),
                provider: "acme/edge".to_owned(),
                model: "model/b".to_owned(),
                is_default: false,
                max_context: Some(64_000),
                input_modalities: vec!["text".to_owned()],
                modality_limits: Vec::new(),
                reasoning: ReasoningCapsView {
                    supported: true,
                    can_disable: true,
                    efforts: vec!["medium".to_owned()],
                    default_effort: None,
                    supports_budget: false,
                    max_budget: None,
                },
            },
        ],
    }
}

#[test]
fn agent_never_defaults_to_first_in_list_and_policies_enforced() {
    let cat = fixture_catalog(SessionAgentPolicyView::WorkspaceAllAuthorized, None);
    let err = resolve_selection(&PrecedenceLayers::default(), &cat);
    assert!(matches!(err, Err(PrecedenceError::AgentRequired { .. })));

    let mut allowed = BTreeSet::new();
    allowed.insert("alpha".to_owned());
    let allow_cat = fixture_catalog(
        SessionAgentPolicyView::WorkspaceAllowList(allowed),
        Some("alpha"),
    );
    let denied = resolve_selection(
        &PrecedenceLayers {
            agent_override: Some("beta".to_owned()),
            ..PrecedenceLayers::default()
        },
        &allow_cat,
    );
    assert!(matches!(
        denied,
        Err(PrecedenceError::AgentDisallowed { .. })
    ));

    let none_cat = fixture_catalog(SessionAgentPolicyView::None, Some("alpha"));
    assert!(matches!(
        resolve_selection(&PrecedenceLayers::default(), &none_cat),
        Err(PrecedenceError::AgentDisallowed { .. })
    ));
}

#[test]
fn four_level_precedence_and_separate_provider_model_resolution()
-> Result<(), Box<dyn std::error::Error>> {
    let cat = fixture_catalog(
        SessionAgentPolicyView::WorkspaceAllAuthorized,
        Some("alpha"),
    );
    let layers = PrecedenceLayers {
        agent_override: Some("beta".to_owned()),
        agent_session: Some("alpha".to_owned()),
        agent_config: Some("alpha".to_owned()),
        model_session: Some(ModelSelector::ProviderModel {
            provider: "acme/edge".to_owned(),
            model: "model/a".to_owned(),
        }),
        model_config: Some(ModelSelector::Binding("alt".to_owned())),
        effort_config: Some(EffortSpec::Effort("high".to_owned())),
        ..PrecedenceLayers::default()
    };
    let eff = resolve_selection(&layers, &cat)?;
    assert_eq!(eff.agent, "beta");
    assert_eq!(eff.agent_source, SelectionSource::Override);
    assert_eq!(eff.binding.alias, "primary");
    assert_eq!(eff.model_source, SelectionSource::Session);
    assert_eq!(eff.reasoning, Some(EffortSpec::Effort("high".to_owned())));
    assert_eq!(eff.reasoning_source, Some(SelectionSource::Config));

    // Exact slashed provider/model matches against catalog without splitting wrongly.
    let parsed = ModelSelector::parse("acme/edge/model/b", &cat.bindings);
    assert_eq!(
        parsed,
        Some(ModelSelector::ProviderModel {
            provider: "acme/edge".to_owned(),
            model: "model/b".to_owned(),
        })
    );
    Ok(())
}

#[test]
fn incompatible_effort_blocks_send_with_valid_alternatives()
-> Result<(), Box<dyn std::error::Error>> {
    let cat = fixture_catalog(
        SessionAgentPolicyView::WorkspaceAllAuthorized,
        Some("alpha"),
    );
    let err = resolve_selection(
        &PrecedenceLayers {
            effort_override: Some(EffortSpec::Off),
            ..PrecedenceLayers::default()
        },
        &cat,
    );
    let Err(PrecedenceError::IncompatibleEffort { alternatives, .. }) = err else {
        return Err("expected IncompatibleEffort".into());
    };
    assert!(alternatives.contains("low"));
    assert!(alternatives.contains("high"));
    assert!(!alternatives.contains("off"));

    let over_budget = resolve_selection(
        &PrecedenceLayers {
            effort_override: Some(EffortSpec::Budget(99_999)),
            ..PrecedenceLayers::default()
        },
        &cat,
    );
    assert!(matches!(
        over_budget,
        Err(PrecedenceError::IncompatibleEffort { .. })
    ));
    Ok(())
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "single exhaustive slash command test"
)]
fn slash_commands_parse_reject_unsupported_and_suggest_contextually()
-> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(parse_slash_command("hello world")?, None);
    assert_eq!(
        parse_slash_command("/session")?,
        Some(SlashCommand::SessionShow)
    );
    assert_eq!(
        parse_slash_command("/session new")?,
        Some(SlashCommand::SessionNew)
    );
    assert_eq!(
        parse_slash_command("/session sess-42")?,
        Some(SlashCommand::SessionSwitch("sess-42".to_owned()))
    );
    assert_eq!(
        parse_slash_command("/agent alpha")?,
        Some(SlashCommand::AgentSet("alpha".to_owned()))
    );
    assert_eq!(
        parse_slash_command("/model acme/edge/model/a")?,
        Some(SlashCommand::ModelSet("acme/edge/model/a".to_owned()))
    );
    assert_eq!(
        parse_slash_command("/effort high")?,
        Some(SlashCommand::EffortSet("high".to_owned()))
    );
    assert_eq!(
        parse_slash_command("/compact")?,
        Some(SlashCommand::Compact)
    );
    assert_eq!(
        parse_slash_command("/diff")?,
        Some(SlashCommand::Diff { close: false })
    );
    assert_eq!(
        parse_slash_command("/diff close")?,
        Some(SlashCommand::Diff { close: true })
    );
    assert_eq!(
        parse_slash_command("/theme bone")?,
        Some(SlashCommand::ThemeSet("bone".to_owned()))
    );
    assert_eq!(parse_slash_command("/clear")?, Some(SlashCommand::Clear));
    assert_eq!(parse_slash_command("/help")?, Some(SlashCommand::Help));
    assert_eq!(parse_slash_command("/exit")?, Some(SlashCommand::Exit));
    assert_eq!(
        parse_slash_command("/delivery")?,
        Some(SlashCommand::DeliveryShow)
    );
    assert_eq!(
        parse_slash_command("/delivery queue")?,
        Some(SlashCommand::DeliverySet(
            north_cli::repl::config::StreamingDeliveryPolicy::Queue
        ))
    );
    assert_eq!(
        parse_slash_command("/delivery interrupt")?,
        Some(SlashCommand::DeliverySet(
            north_cli::repl::config::StreamingDeliveryPolicy::Interrupt
        ))
    );
    assert!(matches!(
        parse_slash_command("/delivery bogus"),
        Err(CommandParseError::InvalidArgs { .. })
    ));

    assert!(matches!(
        parse_slash_command("/fork"),
        Err(CommandParseError::Unsupported { .. })
    ));
    assert!(matches!(
        parse_slash_command("/rewind"),
        Err(CommandParseError::Unsupported { .. })
    ));
    assert!(matches!(
        parse_slash_command("/unknown"),
        Err(CommandParseError::Unknown { .. })
    ));

    let comp = complete_command("/comp");
    assert_eq!(comp.len(), 1);
    assert_eq!(comp.first().map(|s| s.value.as_str()), Some("/compact"));
    let co = complete_command("/co");
    assert!(co.iter().any(|s| s.value == "/compact"));
    assert!(co.iter().any(|s| s.value == "/copy"));

    let cat = fixture_catalog(
        SessionAgentPolicyView::WorkspaceAllAuthorized,
        Some("alpha"),
    );
    let ui = UiConfig::default();
    let effort_sugs = suggest_arguments("/effort ", Some(&cat), cat.bindings.first(), &ui, &[]);
    assert!(effort_sugs.iter().any(|s| s.value == "/effort low"));
    assert!(!effort_sugs.iter().any(|s| s.value == "/effort off"));
    let agent_sugs = suggest_arguments("/agent b", Some(&cat), None, &ui, &[]);
    assert_eq!(agent_sugs.len(), 1);
    assert_eq!(
        agent_sugs.first().map(|s| s.value.as_str()),
        Some("/agent beta")
    );
    let deliv_sugs = suggest_arguments("/delivery ", Some(&cat), None, &ui, &[]);
    assert_eq!(deliv_sugs.len(), 3);
    assert!(deliv_sugs.iter().any(|s| s.value == "/delivery steer"));
    assert!(deliv_sugs.iter().any(|s| s.value == "/delivery queue"));
    assert!(deliv_sugs.iter().any(|s| s.value == "/delivery interrupt"));
    Ok(())
}
