//! One installed model binding as exposed to authorized extensions.

use norte_core::{GenerationCapabilities, ModelRef};
use north_selection::BindingAlias;

/// An effectively installed binding.
///
/// Capabilities come from the definitive composition of ICR evidence,
/// operator configuration, overrides, restrictions and SDK validation. No
/// credential, transport, secret, supervisor or executable model handle is
/// part of this descriptor.
#[derive(Clone, Debug)]
pub struct BindingDescriptor {
    /// Local installation alias; it grants no authority by itself.
    pub alias: BindingAlias,
    /// Native provider and model identity, kept independent.
    pub model: ModelRef,
    /// Effective generation capabilities of the composed binding.
    pub capabilities: GenerationCapabilities,
}
