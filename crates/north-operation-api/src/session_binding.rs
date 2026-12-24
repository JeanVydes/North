//! Authorized session metadata lookup for operation extensions.
use async_trait::async_trait;
use north_extension_api::ServiceContract;
use raep_types::{Principal, SessionId};

use crate::RuntimeError;

/// Read-only access to authorized session metadata.
///
/// This exposes only the metadata needed by operation extensions. It does not
/// expose supervision, admission, cancellation or store mutation.
#[async_trait]
pub trait SessionBinding: Send + Sync {
    /// Returns the concrete agent id bound to an open owned agent session.
    ///
    /// # Errors
    /// Returns a typed runtime failure when the lookup cannot be completed.
    async fn agent_for_session(
        &self,
        principal: &Principal,
        session: &SessionId,
    ) -> Result<Option<String>, RuntimeError>;
}

/// Host service identity for [`SessionBinding`].
pub struct SessionBindingContract;

impl ServiceContract for SessionBindingContract {
    type Service = dyn SessionBinding;

    const ID: &'static str = "north.session.binding";
    const VERSION: &'static str = "0.1.0";
}
