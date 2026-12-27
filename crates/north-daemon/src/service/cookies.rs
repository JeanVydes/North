//! Opt-in browser session cookie daemon entrypoint.
use super::input::ComposedInput;
use super::{
    Arc, BoundModel, Future, Model, OperationRegistry, RuntimeSettings, ScopeCheck, Store,
    Supervisor, runner, wire,
};

/// Run a loopback daemon with optional browser session cookie authentication
/// enabled on `/raep/v3/session` and `/raep/v3/ws`.
///
/// # Errors
/// Returns startup, composition, transport, supervisor or drain failures.
#[allow(
    clippy::too_many_arguments,
    reason = "extends north_daemon::run with optional CookieSessionPolicy"
)]
pub async fn run_with_cookies<S, M, P>(
    settings: RuntimeSettings,
    store: S,
    provider: M,
    binding_fingerprint: [u8; 32],
    agents: Arc<dyn north_agents::AgentRegistry>,
    cookie_sessions: Option<raep_http::CookieSessionPolicy>,
    shutdown: impl Future<Output = ()>,
    compose: impl FnOnce(&Supervisor<S>) -> Result<(OperationRegistry, P), Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>>
where
    S: Store + Send + Sync + 'static,
    M: Model + 'static,
    P: Fn(&ScopeCheck) -> bool + Send + Sync + 'static,
{
    let provider: Arc<dyn Model> = Arc::new(provider);
    runner::serve_bound(
        settings,
        wire::Limits::default().resolve()?,
        store,
        ComposedInput {
            bindings: std::collections::BTreeMap::from([(
                north_selection::BindingAlias::new("text")?,
                BoundModel::new(Arc::clone(&provider), binding_fingerprint),
            )]),
            default: Some(north_selection::BindingAlias::new("text")?),
            text: Some(wire::TextServices::new(
                north_selection::BindingAlias::new("text")?,
                std::collections::BTreeMap::from([(
                    north_selection::BindingAlias::new("text")?,
                    BoundModel::new(provider, binding_fingerprint),
                )]),
            )),
            agents,
            grants: std::collections::BTreeMap::new(),
            retention: crate::retention::RetentionLimits::default(),
            extensions: None,
            cookie_sessions,
            generation: None,
            durable_journal: None,
        },
        shutdown,
        compose,
    )
    .await?;
    Ok(())
}
