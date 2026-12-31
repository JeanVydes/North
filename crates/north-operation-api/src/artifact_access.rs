//! Host-owned read-only access to session-authorized uploaded artifacts.

use async_trait::async_trait;
use north_domain::ArtifactId;
use north_extension_api::ServiceContract;
use raep_types::{Principal, SessionId};

use crate::RuntimeError;

/// Read-only access to finalized artifacts authorized for `(principal, session)`.
///
/// Extensions use this contract to pull uploaded bytes and persist them into
/// their own durable conversation storage without accessing host internals.
#[async_trait]
pub trait ArtifactAccess: Send + Sync {
    /// Returns verified bytes for `id` when owned by `(principal, session)`.
    ///
    /// Absence or ownership mismatch returns `Ok(None)`. Integrity failure
    /// returns `Err(RuntimeError::Failed { .. })`.
    ///
    /// # Errors
    /// Returns a typed runtime error on integrity or backend failure.
    async fn read_session_artifact(
        &self,
        principal: &Principal,
        session: &SessionId,
        id: ArtifactId,
    ) -> Result<Option<Vec<u8>>, RuntimeError>;
}

/// Host service identity for [`ArtifactAccess`].
pub struct ArtifactAccessContract;

impl ServiceContract for ArtifactAccessContract {
    type Service = dyn ArtifactAccess;

    const ID: &'static str = "north.artifacts.access";
    const VERSION: &'static str = "0.1.0";
}
