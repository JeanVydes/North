//! Installed text bindings and the inference selection content they read.

#[allow(
    clippy::wildcard_imports,
    reason = "module split keeps the parent scope explicit"
)]
use super::*;

/// Installed text bindings: one agent descriptor, one default alias and the
/// rest selectable per execution through the inference selection part.
pub(crate) struct TextServices {
    pub(crate) descriptor: AgentDescriptor,
    pub(super) default: north_selection::BindingAlias,
    pub(super) bindings: BTreeMap<north_selection::BindingAlias, BoundModel>,
}

impl TextServices {
    pub(crate) fn new(
        descriptor: AgentDescriptor,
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

/// One text prompt and at most one inference selection, read from the generic
/// operation content. Anything else is not a request this host serves.
pub(super) fn inference_content(
    content: &[ContentPart],
) -> Result<(String, Option<north_selection::BindingAlias>), RuntimeError> {
    let mut prompt = None;
    let mut selected = None;
    for part in content {
        match part {
            ContentPart::Text(value) if prompt.is_none() => prompt = Some(value.clone()),
            ContentPart::Extension(extension)
                if extension.name.as_str() == north_selection::EXTENSION =>
            {
                if selected.is_some() {
                    return Err(RuntimeError::Unsupported);
                }
                let choice = north_selection::Selection::deserialize(extension.payload.clone())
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
