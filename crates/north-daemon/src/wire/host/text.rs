//! Installed text bindings and the inference selection content they read.

use super::{BTreeMap, BoundModel, NorthAgent, RuntimeError};
use raep_types::{ExtensionContent, ExtensionName};

/// Installed text bindings: one public agent descriptor, one default alias and
/// the rest selectable per execution through the inference selection part.
pub(crate) struct TextServices {
    pub(crate) descriptor: NorthAgent,
    pub(crate) default: north_selection::BindingAlias,
    pub(crate) bindings: BTreeMap<north_selection::BindingAlias, BoundModel>,
}

impl TextServices {
    pub(crate) fn new(
        descriptor: NorthAgent,
        default: north_selection::BindingAlias,
        bindings: BTreeMap<north_selection::BindingAlias, BoundModel>,
    ) -> Self {
        Self {
            descriptor,
            default,
            bindings,
        }
    }

    /// The installed binding for an explicit selection, or the default one.
    pub(super) fn model(
        &self,
        selected: Option<&north_selection::BindingAlias>,
    ) -> Result<&BoundModel, RuntimeError> {
        self.bindings
            .get(selected.unwrap_or(&self.default))
            .ok_or(RuntimeError::NotFound)
    }
}

/// One text prompt and at most one inference selection, read from native Norte
/// message parts. Anything else is not a request this host serves.
pub(super) fn inference_content(
    parts: &[norte::Part],
) -> Result<(String, Option<north_selection::BindingAlias>), RuntimeError> {
    let mut prompt = None;
    let mut selected = None;
    for part in parts {
        match part {
            norte::Part::Text(text) if prompt.is_none() => prompt = Some(text.text.clone()),
            norte::Part::Extension(extension)
                if extension.namespace == north_selection::EXTENSION =>
            {
                if selected.is_some() {
                    return Err(RuntimeError::Unsupported);
                }
                let name = ExtensionName::new(extension.namespace.clone())
                    .map_err(|_| RuntimeError::Unsupported)?;
                let content = ExtensionContent {
                    name,
                    payload: extension.data.clone(),
                };
                let choice = north_selection::Selection::from_extension_content(&content)
                    .map_err(|_| RuntimeError::Unsupported)?;
                selected = Some(choice.binding);
            }
            _ => return Err(RuntimeError::Unsupported),
        }
    }
    let prompt = prompt.ok_or(RuntimeError::Unsupported)?;
    if prompt.is_empty() || prompt.len() > 65_536 {
        return Err(RuntimeError::Unsupported);
    }
    Ok((prompt, selected))
}
