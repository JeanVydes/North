//! Generation-scoped session creation and bounded admission reclamation on [`Supervisor`].

use crate::{
    AdmissionGeneration, Fingerprint, Owner, RequestKey, SessionAgentBinding, SessionId, Store,
};

use super::{Supervised, Supervisor, store_error};

impl<S: Store + Send + Sync + 'static> Supervisor<S> {
    /// Create an owned session in an explicit admission generation or replay its receipt.
    ///
    /// # Errors
    /// Reports retired generations, failed scope, precondition, or persistence checks.
    pub async fn create_in_generation(
        &self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
        policy: Option<&SessionAgentBinding>,
        generation: AdmissionGeneration,
    ) -> Supervised<SessionId, S::Error> {
        self.shared.authorize(owner)?;
        let id = match policy {
            Some(policy) => {
                self.shared
                    .store
                    .create_with_policy_in_generation(
                        owner,
                        key,
                        fingerprint,
                        session,
                        policy,
                        generation,
                    )
                    .await
            }
            None => {
                self.shared
                    .store
                    .create_in_generation(owner, key, fingerprint, session, generation)
                    .await
            }
        }
        .map_err(store_error)?;
        Ok(id)
    }

    /// Retire terminal records and tombstones below `new_floor` for one session.
    ///
    /// # Errors
    /// Reports missing scope, active or live retained work below `new_floor`,
    /// generation-floor regression, or unsupported backends.
    pub async fn retire_session_generation(
        &self,
        owner: &Owner,
        session: &SessionId,
        new_floor: AdmissionGeneration,
    ) -> Supervised<usize, S::Error> {
        self.shared.authorize(owner)?;
        self.shared
            .store
            .retire_session_generation(owner, session, new_floor)
            .await
            .map_err(store_error)
    }

    /// Retire sessionless terminal records and tombstones below `new_floor`.
    ///
    /// # Errors
    /// Reports active or live retained work below `new_floor`, generation-floor
    /// regression, or unsupported backends.
    pub async fn retire_sessionless_generation(
        &self,
        owner: &Owner,
        new_floor: AdmissionGeneration,
    ) -> Supervised<usize, S::Error> {
        self.shared.authorize(owner)?;
        self.shared
            .store
            .retire_sessionless_generation(owner, new_floor)
            .await
            .map_err(store_error)
    }

    /// Retire closed sessions and their terminal evidence strictly below `new_floor`.
    ///
    /// # Errors
    /// Reports active or live retained work below `new_floor`, generation-floor
    /// regression, capacity exhaustion, or unsupported backends.
    pub async fn retire_closed_sessions(
        &self,
        owner: &Owner,
        new_floor: AdmissionGeneration,
    ) -> Supervised<usize, S::Error> {
        self.shared.authorize(owner)?;
        self.shared
            .store
            .retire_closed_sessions(owner, new_floor)
            .await
            .map_err(store_error)
    }

    /// Retire all sessions, terminal records, and tombstones in `owner` below `new_floor`.
    ///
    /// # Errors
    /// Reports active or live retained work in `owner`, generation-floor
    /// regression, capacity exhaustion, or unsupported backends.
    pub async fn retire_scope(
        &self,
        owner: &Owner,
        new_floor: AdmissionGeneration,
    ) -> Supervised<usize, S::Error> {
        self.shared.authorize(owner)?;
        self.shared
            .store
            .retire_scope(owner, new_floor)
            .await
            .map_err(store_error)
    }

    /// Reclaim all eligible sealed generations across open sessions, sessionless
    /// admissions, and closed sessions when generation coordination is enabled.
    ///
    /// # Errors
    /// Reports scope authorization or unexpected store failures.
    pub async fn reclaim_eligible(&self, owner: &Owner) -> Supervised<(), S::Error> {
        self.shared.authorize(owner)?;
        match &self.shared.epoch {
            Some(coordinator) => coordinator.reclaim_all(&self.shared.store, owner).await,
            None => Ok(()),
        }
    }
}
