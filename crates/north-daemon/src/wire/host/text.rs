//! Installed text bindings and the inference selection content they read.

use super::{BTreeMap, BoundModel, NorthAgent, RuntimeError};
use norte::Message;
use raep_types::{ExtensionContent, ExtensionName};

/// Largest serialized submitted message the stock text service admits.
/// Aligned with the operation payload policy: one frame can carry at
/// most this much submitted content, so the bound is checked before
/// admission rather than discovered at the provider.
pub(super) const MAX_SUBMIT_BYTES: usize = 1024 * 1024;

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

/// Extracts the optional inference selection from a submitted native
/// message and returns the message that remains for the provider: the
/// selection part is North-internal routing content and is removed,
/// every other part (text, media, tool results, extensions of other
/// namespaces) is forwarded unchanged with the original envelope,
/// including its role, origin and cache class. A message with no
/// remaining parts, more than one selection, an undecodable selection
/// or an oversized serialization is not a request this host serves.
pub(super) fn submit_message(
    message: &Message,
) -> Result<(Message, Option<north_selection::BindingAlias>), RuntimeError> {
    let mut selected = None;
    let mut parts = Vec::with_capacity(message.parts.len());
    for part in &message.parts {
        match part {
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
            other => parts.push(other.clone()),
        }
    }
    if parts.is_empty() {
        return Err(RuntimeError::Unsupported);
    }
    let mut submitted = message.clone();
    submitted.parts = parts;
    let bytes = serde_json::to_vec(&submitted).map_err(|_| RuntimeError::Unsupported)?;
    if bytes.len() > MAX_SUBMIT_BYTES {
        return Err(RuntimeError::Unsupported);
    }
    Ok((submitted, selected))
}
