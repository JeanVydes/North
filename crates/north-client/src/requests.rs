//! Typed outbound request builders shared across all client presentations.

use crate::config::DEFAULT_MAX_RAW_INPUT_BYTES;
use crate::errors::{ClientCoreError, RawInputError};
use north_domain::{ExtensionPart, InvocationId, Message, OperationContractId, Part, ResourceRef};
use north_selection::{BindingAlias, Selection};

/// Request to submit one typed North message on the active session.
///
/// An optional [`BindingAlias`] selects among operator-installed bindings via
/// `north-selection` (`north.inference`). Selecting an alias grants nothing;
/// the host still authorizes the effective binding before admission.
#[derive(Clone, Debug)]
pub struct SubmissionRequest {
    message: Message,
    binding: Option<BindingAlias>,
    invocation: InvocationId,
}

impl SubmissionRequest {
    /// Creates a submission with a fresh random [`InvocationId`].
    #[must_use]
    pub fn new(message: Message) -> Self {
        Self {
            message,
            binding: None,
            invocation: InvocationId::generate(),
        }
    }

    /// Requests a specific installed binding alias for this execution.
    #[must_use]
    pub fn with_binding(mut self, alias: BindingAlias) -> Self {
        self.binding = Some(alias);
        self
    }

    /// Sets an explicit idempotent invocation identifier.
    #[must_use]
    pub fn with_invocation(mut self, invocation: InvocationId) -> Self {
        self.invocation = invocation;
        self
    }

    /// Borrows the invocation identifier that will be sent.
    #[must_use]
    pub fn invocation(&self) -> &InvocationId {
        &self.invocation
    }

    /// Consumes this request into the final message (encoding any binding selection)
    /// and its invocation identifier.
    pub(crate) fn into_wire<E: std::error::Error + 'static>(
        self,
    ) -> Result<(InvocationId, Message), ClientCoreError<E>> {
        let mut message = self.message;
        if let Some(alias) = self.binding {
            let content = Selection { binding: alias }
                .extension_content()
                .map_err(|_| ClientCoreError::BindingSelection)?;
            message.parts.push(Part::Extension(ExtensionPart {
                namespace: content.name.to_string(),
                data: content.payload,
            }));
        }
        Ok((self.invocation, message))
    }
}

/// Strongly typed invocation request for a discovered operation contract.
#[derive(Clone, Debug)]
pub struct TypedInvocation<I> {
    /// Exact discovered operation contract identifier.
    pub contract: OperationContractId,
    /// Target resource authorized independently of the calling session.
    pub resource: ResourceRef,
    /// Typed operation input serialized at the wire boundary.
    pub input: I,
    /// Stable invocation identifier for idempotency.
    pub invocation: InvocationId,
}

impl<I> TypedInvocation<I> {
    /// Creates a typed invocation with a fresh random [`InvocationId`].
    #[must_use]
    pub fn new(contract: OperationContractId, resource: ResourceRef, input: I) -> Self {
        Self {
            contract,
            resource,
            input,
            invocation: InvocationId::generate(),
        }
    }

    /// Overrides the invocation identifier for explicit idempotent retries.
    #[must_use]
    pub fn with_invocation(mut self, invocation: InvocationId) -> Self {
        self.invocation = invocation;
        self
    }
}

/// Bounded raw-JSON invocation request for schema-driven generic consumers.
///
/// The payload is stored as a size-bounded UTF-8 JSON string rather than an
/// untyped dynamic map, and validated by the RAEP codec before transmission.
#[derive(Clone, Debug)]
pub struct RawInvocation {
    /// Exact discovered operation contract identifier.
    pub contract: OperationContractId,
    /// Target resource authorized independently of the calling session.
    pub resource: ResourceRef,
    /// Bounded UTF-8 JSON text matching the operation's discovered input schema.
    pub input_json: String,
    /// Stable invocation identifier for idempotency.
    pub invocation: InvocationId,
}

impl RawInvocation {
    /// Creates a raw invocation bounded by `max_bytes`.
    ///
    /// # Errors
    /// Returns [`RawInputError::TooLarge`] when `input_json` exceeds `max_bytes`
    /// or [`RawInputError::Empty`] when `input_json` is empty.
    pub fn new(
        contract: OperationContractId,
        resource: ResourceRef,
        input_json: impl Into<String>,
        max_bytes: usize,
    ) -> Result<Self, RawInputError> {
        let input_json = input_json.into();
        if input_json.trim().is_empty() {
            return Err(RawInputError::Empty);
        }
        if input_json.len() > max_bytes {
            return Err(RawInputError::TooLarge);
        }
        Ok(Self {
            contract,
            resource,
            input_json,
            invocation: InvocationId::generate(),
        })
    }

    /// Creates a raw invocation using [`DEFAULT_MAX_RAW_INPUT_BYTES`].
    ///
    /// # Errors
    /// As for [`Self::new`].
    pub fn with_default_limit(
        contract: OperationContractId,
        resource: ResourceRef,
        input_json: impl Into<String>,
    ) -> Result<Self, RawInputError> {
        Self::new(contract, resource, input_json, DEFAULT_MAX_RAW_INPUT_BYTES)
    }

    /// Overrides the invocation identifier for explicit idempotent retries.
    #[must_use]
    pub fn with_invocation(mut self, invocation: InvocationId) -> Self {
        self.invocation = invocation;
        self
    }
}
