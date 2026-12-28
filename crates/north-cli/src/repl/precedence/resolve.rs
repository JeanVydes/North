//! Resolver logic enforcing 4-level precedence and reasoning compatibility.

use super::{
    CatalogBinding, CatalogSnapshot, EffectiveSelection, EffortSpec, ModelSelector,
    PrecedenceError, PrecedenceLayers, SelectionSource, SessionAgentPolicyView,
};

fn pick_first<T: Clone>(
    over: Option<&T>,
    session: Option<&T>,
    config: Option<&T>,
    server: Option<&T>,
) -> Option<(T, SelectionSource)> {
    if let Some(v) = over {
        return Some((v.clone(), SelectionSource::Override));
    }
    if let Some(v) = session {
        return Some((v.clone(), SelectionSource::Session));
    }
    if let Some(v) = config {
        return Some((v.clone(), SelectionSource::Config));
    }
    server.map(|v| (v.clone(), SelectionSource::ServerDefault))
}

/// Resolves agent, model, and reasoning strictly honoring the 4-level precedence.
///
/// # Errors
/// Returns [`PrecedenceError`] when agent/model is missing, disallowed, unknown,
/// ambiguous, or when the chosen reasoning effort is incompatible with the model.
pub fn resolve_selection(
    layers: &PrecedenceLayers,
    catalog: &CatalogSnapshot,
) -> Result<EffectiveSelection, PrecedenceError> {
    let server_agent = match &catalog.session_policy {
        SessionAgentPolicyView::Fixed(id) => Some(id.clone()),
        _ => catalog.default_agent.clone(),
    };
    let (agent_id, agent_source) = pick_first(
        layers.agent_override.as_ref(),
        layers.agent_session.as_ref(),
        layers.agent_config.as_ref(),
        server_agent.as_ref(),
    )
    .ok_or_else(|| PrecedenceError::AgentRequired {
        available: catalog
            .agents
            .iter()
            .map(|a| a.id.as_str())
            .collect::<Vec<_>>()
            .join(", "),
    })?;

    let agent_def = catalog
        .agents
        .iter()
        .find(|a| a.id == agent_id)
        .ok_or_else(|| PrecedenceError::UnknownAgent {
            agent: agent_id.clone(),
        })?;
    check_policy(&catalog.session_policy, &agent_id)?;

    let server_model = agent_def
        .default_model
        .clone()
        .or_else(|| catalog.default_binding.clone().map(ModelSelector::Binding));
    let (selected_model, model_source) = pick_first(
        layers.model_override.as_ref(),
        layers.model_session.as_ref(),
        layers.model_config.as_ref(),
        server_model.as_ref(),
    )
    .ok_or(PrecedenceError::ModelRequired)?;

    let binding = match_binding(&selected_model, &catalog.bindings)?.clone();
    let model_override = matches!(
        model_source,
        SelectionSource::Override | SelectionSource::Session | SelectionSource::Config
    )
    .then_some(selected_model);

    let effort_choice = pick_first(
        layers.effort_override.as_ref(),
        layers.effort_session.as_ref(),
        layers.effort_config.as_ref(),
        agent_def.default_reasoning.as_ref(),
    );
    let (reasoning, reasoning_source) = match effort_choice {
        Some((spec, source)) => {
            validate_effort(&spec, &binding)?;
            (Some(spec), Some(source))
        }
        None => (None, None),
    };

    Ok(EffectiveSelection {
        agent: agent_id,
        agent_source,
        binding,
        model_override,
        model_source,
        reasoning,
        reasoning_source,
    })
}

fn check_policy(policy: &SessionAgentPolicyView, agent: &str) -> Result<(), PrecedenceError> {
    let allowed = match policy {
        SessionAgentPolicyView::Fixed(fixed) => fixed == agent,
        SessionAgentPolicyView::WorkspaceAllowList(list) => list.contains(agent),
        SessionAgentPolicyView::WorkspaceAllAuthorized => true,
        SessionAgentPolicyView::None => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(PrecedenceError::AgentDisallowed {
            agent: agent.to_owned(),
        })
    }
}

fn match_binding<'a>(
    selector: &ModelSelector,
    bindings: &'a [CatalogBinding],
) -> Result<&'a CatalogBinding, PrecedenceError> {
    match selector {
        ModelSelector::Binding(alias) => {
            bindings.iter().find(|b| &b.alias == alias).ok_or_else(|| {
                PrecedenceError::ModelUnavailable {
                    selector: selector.display(),
                }
            })
        }
        ModelSelector::ProviderModel { provider, model } => {
            let mut matches = bindings
                .iter()
                .filter(|b| &b.provider == provider && &b.model == model);
            match (matches.next(), matches.next()) {
                (Some(found), None) => Ok(found),
                (None, _) => Err(PrecedenceError::ModelUnavailable {
                    selector: selector.display(),
                }),
                (Some(_), Some(_)) => Err(PrecedenceError::ModelAmbiguous {
                    selector: selector.display(),
                }),
            }
        }
    }
}

/// Validates one reasoning expression against a resolved binding's capabilities.
///
/// # Errors
/// Returns [`PrecedenceError::IncompatibleEffort`] listing valid alternatives.
pub fn validate_effort(spec: &EffortSpec, binding: &CatalogBinding) -> Result<(), PrecedenceError> {
    let caps = &binding.reasoning;
    let valid = match spec {
        EffortSpec::Auto => true,
        EffortSpec::Off => !caps.supported || caps.can_disable,
        EffortSpec::Effort(level) => caps.supported && caps.efforts.iter().any(|e| e == level),
        EffortSpec::Budget(tokens) => {
            caps.supported
                && caps.supports_budget
                && *tokens > 0
                && caps.max_budget.is_none_or(|max| *tokens <= max)
        }
    };
    if valid {
        Ok(())
    } else {
        Err(PrecedenceError::IncompatibleEffort {
            requested: spec.display(),
            model: format!("{}/{}", binding.provider, binding.model),
            alternatives: caps.valid_alternatives().join(", "),
        })
    }
}
