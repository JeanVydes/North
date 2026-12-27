//! Guarded generation reclamation stepping down on live-work conflicts.

use crate::{Owner, SessionId, Store, StoreError};

use super::super::{Supervised, SupervisionError, store_error};
use super::GenerationCoordinator;

impl GenerationCoordinator {
    pub(crate) async fn reclaim_eligible<S: Store + Send + Sync + 'static>(
        &self,
        store: &S,
        owner: &Owner,
        session: Option<&SessionId>,
    ) -> Supervised<(), S::Error> {
        let candidates = {
            let mut state = self.state.lock().map_err(|_| SupervisionError::Unknown)?;
            state.scope_mut(session).reclaim_candidates()
        };
        for new_floor in candidates {
            let outcome = match session {
                Some(id) => store.retire_session_generation(owner, id, new_floor).await,
                None => store.retire_sessionless_generation(owner, new_floor).await,
            };
            match outcome {
                Ok(_) => {
                    if let Ok(mut state) = self.state.lock() {
                        state
                            .scope_mut(session)
                            .sealed_unretired
                            .retain(|&g| g >= new_floor);
                    }
                    break;
                }
                Err(StoreError::Conflict) => {}
                Err(StoreError::Missing) if session.is_some() => {
                    if let Ok(mut state) = self.state.lock()
                        && let Some(id) = session
                    {
                        state.sessions.remove(id);
                    }
                    break;
                }
                Err(error) => return Err(store_error(error)),
            }
        }
        self.reclaim_closed(store, owner).await
    }

    pub(crate) async fn reclaim_all<S: Store + Send + Sync + 'static>(
        &self,
        store: &S,
        owner: &Owner,
    ) -> Supervised<(), S::Error> {
        let sessions: Vec<SessionId> = {
            let state = self.state.lock().map_err(|_| SupervisionError::Unknown)?;
            state.sessions.keys().cloned().collect()
        };
        for session in sessions {
            self.reclaim_eligible(store, owner, Some(&session)).await?;
        }
        self.reclaim_eligible(store, owner, None).await
    }

    async fn reclaim_closed<S: Store + Send + Sync + 'static>(
        &self,
        store: &S,
        owner: &Owner,
    ) -> Supervised<(), S::Error> {
        let candidates = {
            let state = self.state.lock().map_err(|_| SupervisionError::Unknown)?;
            let mut floors = Vec::new();
            for &generation in &state.sealed_closed {
                if let Some(floor) = generation.next() {
                    floors.push(floor);
                }
            }
            floors.reverse();
            floors
        };
        for new_floor in candidates {
            match store.retire_closed_sessions(owner, new_floor).await {
                Ok(_) => {
                    if let Ok(mut state) = self.state.lock() {
                        state.sealed_closed.retain(|&g| g >= new_floor);
                    }
                    break;
                }
                Err(StoreError::Conflict) => {}
                Err(error) => return Err(store_error(error)),
            }
        }
        Ok(())
    }
}
