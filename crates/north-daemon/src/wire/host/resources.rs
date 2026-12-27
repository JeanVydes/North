//! RAEP resource membership and projection for the stock host.

use super::{Host, execution_id, failure, session_id};
use north_domain::NorthDomain;
use north_operation_api::ResourceRef;
use north_runtime::Store;
use raep_ports::{ResourceAccess, RuntimeError, RuntimeFuture};
use raep_types::{Principal, ResourceResult, SessionId};

impl<S: Store + Send + Sync + 'static> ResourceAccess<NorthDomain> for Host<S> {
    fn belongs_to<'a>(
        &'a self,
        principal: &'a Principal,
        session: &'a SessionId,
        resource: &'a ResourceRef,
    ) -> RuntimeFuture<'a, bool> {
        Box::pin(async move {
            let _operation = self.enter(principal)?;
            match resource {
                ResourceRef::Execution(id) => self
                    .supervisor
                    .belongs_to_session(&self.owner, &execution_id(id)?, &session_id(session)?)
                    .await
                    .map_err(|error| failure(&error)),
                ResourceRef::Session(id) if id == session => self
                    .supervisor
                    .exists(&self.owner, &session_id(session)?)
                    .await
                    .map_err(|error| failure(&error)),
                // North hosts no registry of extension-owned resources and
                // cannot prove that a particular extension resource belongs to
                // this session. Extension operations are addressed through
                // their session resource and exact operation contract, where
                // the extension handler authorizes its own domain resource.
                // Claiming membership merely because the session exists would
                // violate RAEP's proof contract.
                ResourceRef::Extension(_)
                | ResourceRef::Server
                | ResourceRef::Domain(_)
                | ResourceRef::Session(_) => Ok(false),
            }
        })
    }

    fn resolve<'a>(
        &'a self,
        _: &'a Principal,
        _: &'a ResourceRef,
    ) -> RuntimeFuture<'a, ResourceResult<NorthDomain>> {
        // The stock host serves no resource projection: discovery and
        // operations are its read surface. This is an explicit
        // unsupported, not a silent empty result.
        Box::pin(async { Err(RuntimeError::Unsupported) })
    }
}
