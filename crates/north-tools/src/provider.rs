//! The tool provider contract extensions implement and publish.

use crate::contribution::ToolContribution;
pub use crate::error::ToolProviderError;
use norte_core::{AnyFunction, ToolName};
use north_extension_api::ServiceContract;
use std::sync::Arc;

/// Supplies the tools an extension currently offers.
///
/// The provider owns its concurrency, workers and channels. It receives no
/// extension context here: service references are obtained during
/// initialization and retained.
#[async_trait::async_trait]
pub trait ToolProvider: Send + Sync {
    /// Returns a current contribution set.
    ///
    /// # Errors
    /// Returns a typed provider failure; consumers never treat it as an
    /// empty catalog.
    async fn tools(&self) -> Result<Vec<ToolContribution>, ToolProviderError>;

    /// Whether this provider still authorizes the named tool and its result.
    ///
    /// Static providers may use the default. Revocable providers must check
    /// their own live grant here and during execution. The name is the
    /// provider's original name, even when the consumer uses an alias.
    fn permits(&self, _name: &ToolName) -> bool {
        true
    }

    /// Whether this provider still authorizes the exact captured contribution.
    ///
    /// The default preserves the name-based grant of static providers.
    /// Providers that can retire a contribution and later publish a different
    /// contribution under the same name MUST override this method and check
    /// the contribution identity (for example pointer equality of the captured
    /// `Arc<dyn AnyFunction>`), so a new grant for a reused name can never
    /// reactivate an old captured executor. `function` is the exact executor
    /// captured by the snapshot.
    fn permits_contribution(&self, name: &ToolName, _function: &Arc<dyn AnyFunction>) -> bool {
        self.permits(name)
    }

    /// Whether a previously produced result may enter a new provider request.
    /// Providers with separate disclosure grants can override this check.
    fn permits_disclosure(&self, name: &ToolName) -> bool {
        self.permits(name)
    }

    /// Whether the exact captured contribution may disclose a prior result.
    ///
    /// The default is fail-closed for dynamically republished names: it
    /// requires both that the exact captured `function` is still authorized
    /// by [`Self::permits_contribution`] and that disclosure is permitted by
    /// [`Self::permits_disclosure`]. A retracted executor therefore cannot
    /// regain disclosure merely because a new contribution reuses its name.
    /// Providers with a disclosure grant independent of execution authorization
    /// must override this method and check that grant against `function`.
    fn permits_disclosure_contribution(
        &self,
        name: &ToolName,
        function: &Arc<dyn AnyFunction>,
    ) -> bool {
        self.permits_contribution(name, function) && self.permits_disclosure(name)
    }
}

/// Marker for the multi-provider tool contribution service.
///
/// Consumers declare cardinality `zero-or-more`: an installation with no
/// providers is valid.
pub struct ToolProviderContract;

impl ServiceContract for ToolProviderContract {
    type Service = dyn ToolProvider;

    const ID: &'static str = "north.tools.provider";
    const VERSION: &'static str = "1.0.0";
}
