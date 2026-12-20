//! Extension binding authority and inference composition settings.

use super::{ConfigError, ProviderConfig};
use north_selection::BindingAlias;
use serde::Deserialize;

/// Inference composition settings, independent of the RAEP text endpoint.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct InferenceSettings {
    #[serde(default)]
    pub(super) default_binding: Option<BindingAlias>,
}

/// Explicit per-extension authority over installed bindings.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GrantSettings {
    #[serde(default)]
    bindings: Vec<BindingAlias>,
}

pub(super) fn validate_grants(
    provider: Option<&ProviderConfig>,
    grants: std::collections::BTreeMap<String, GrantSettings>,
) -> Result<
    std::collections::BTreeMap<
        north_extension_api::ExtensionId,
        std::collections::BTreeSet<BindingAlias>,
    >,
    ConfigError,
> {
    let mut validated = std::collections::BTreeMap::new();
    for (name, grant) in grants {
        let extension =
            north_extension_api::ExtensionId::new(name).map_err(|_| ConfigError::Invalid)?;
        let aliases: std::collections::BTreeSet<BindingAlias> =
            grant.bindings.into_iter().collect();
        for alias in &aliases {
            match provider {
                Some(provider) if provider.installs(alias) => {}
                _ => return Err(ConfigError::Invalid),
            }
        }
        validated.insert(extension, aliases);
    }
    Ok(validated)
}
