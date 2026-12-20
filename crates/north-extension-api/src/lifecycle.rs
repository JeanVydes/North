//! The minimal extension lifecycle owned by the host.

use crate::context::ExtensionContext;
use crate::error::ExtensionError;
use crate::identity::ExtensionId;

/// Host-owned lifecycle state of one extension instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionState {
    /// Configured but not enabled.
    Disabled,
    /// Validated and registered, not yet initialized.
    Registered,
    /// Initialization is in progress.
    Initializing,
    /// Initialized and published; services are usable.
    Running,
    /// Shutdown is in progress.
    Stopping,
    /// Shut down cleanly.
    Stopped,
    /// Initialization or shutdown failed.
    Failed(ExtensionFailure),
}

/// A typed lifecycle failure attributed to one extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionFailure {
    extension: ExtensionId,
    message: String,
}

impl ExtensionFailure {
    /// Constructs a failure attribution.
    #[must_use]
    pub fn new(extension: ExtensionId, message: String) -> Self {
        Self { extension, message }
    }

    /// The extension that failed.
    #[must_use]
    pub fn extension(&self) -> &ExtensionId {
        &self.extension
    }

    /// Bounded failure text.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// The only behavior every extension exposes to the host.
///
/// Internal operations belong to the extension and are reached through its
/// published typed services, never through this trait.
#[async_trait::async_trait]
pub trait Extension: Send {
    /// Initializes this instance and publishes its declared services.
    ///
    /// Returns only when published services are usable; on failure the host
    /// calls [`Extension::shutdown`] for partial cleanup.
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError>;

    /// Settles extension-owned activity and releases its resources.
    ///
    /// Providers are not shut down by consumed instances. Cleanup must be
    /// safe after partial initialization failure.
    async fn shutdown(&mut self) -> Result<(), ExtensionError>;
}
