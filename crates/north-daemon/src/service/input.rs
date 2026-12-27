//! Inference and service inputs shared by daemon entrypoints.

use north_runtime::supervisor::BoundModel;

/// Inference inputs shared by the stock, embedded and composed entrypoints.
pub(super) struct ComposedInput {
    pub(super) text: Option<crate::wire::TextServices>,
    pub(super) agents: std::sync::Arc<dyn north_agents::AgentRegistry>,
    pub(super) bindings: std::collections::BTreeMap<north_selection::BindingAlias, BoundModel>,
    pub(super) default: Option<north_selection::BindingAlias>,
    pub(super) grants: std::collections::BTreeMap<
        north_extension_api::ExtensionId,
        std::collections::BTreeSet<north_selection::BindingAlias>,
    >,
    pub(super) retention: crate::retention::RetentionLimits,
    pub(super) extensions: Option<super::ExtensionSetup>,
    pub(super) cookie_sessions: Option<raep_http::CookieSessionPolicy>,
}
