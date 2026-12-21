//! The bounded registration surface handed to one operation source.

use crate::{Behavior, OperationError};
use raep_ports::OperationHandler;
use raep_server::OperationRegistry;
use schemars::JsonSchema;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Host-authorized registration handle passed to one operation source.
///
/// The handle exposes typed registration and a bounded behavior capability.
/// It never exposes the registry, its installed contracts or the runtime
/// supervisor behind admission.
pub struct OperationRegistrar<'a> {
    registry: &'a mut OperationRegistry,
    behavior: Behavior,
}

impl<'a> OperationRegistrar<'a> {
    /// Host-only construction of the capability.
    #[doc(hidden)]
    #[must_use]
    pub fn new(registry: &'a mut OperationRegistry, behavior: Behavior) -> Self {
        Self { registry, behavior }
    }

    /// Registers one typed operation, deriving its wire schemas from its
    /// associated input and output types.
    ///
    /// # Errors
    /// Returns a typed error when RAEP rejects the declaration.
    pub fn register<H>(&mut self, handler: H) -> Result<(), OperationError>
    where
        H: OperationHandler + 'static,
        H::Input: DeserializeOwned + Send + JsonSchema,
        H::Output: Serialize + JsonSchema,
    {
        self.registry
            .register(handler)
            .map_err(OperationError::from)
    }

    /// The host admission capability for this source.
    #[must_use]
    pub fn behavior(&self) -> Behavior {
        self.behavior.clone()
    }
}
