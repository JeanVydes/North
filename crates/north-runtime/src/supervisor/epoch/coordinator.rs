//! Host-side monotonic generation coordinator without holding locks across I/O.

use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

use crate::{
    AdmissionGeneration, ExecutionId, Fingerprint, GenerationWatermarks, Owner, RequestKey,
    SessionAgentBinding, SessionId, Store, StoreError, Submission,
};

use super::super::{Supervised, SupervisionError, store_error};
use super::GenerationPolicy;
use super::state::{AdmissionLease, EpochState, ScopeEpoch};

/// Scope returned when an execution's observation-ack pin is released.
pub(crate) enum Unpinned {
    Session(SessionId),
    Sessionless,
}

/// Coordinates automatic generation assignment, replay probing, and guarded retirement.
pub(crate) struct GenerationCoordinator {
    pub(super) policy: GenerationPolicy,
    pub(super) state: Mutex<EpochState>,
}

impl GenerationCoordinator {
    pub(crate) fn new(
        policy: GenerationPolicy,
        watermarks: Option<GenerationWatermarks>,
    ) -> Arc<Self> {
        Arc::new(Self {
            policy,
            state: Mutex::new(EpochState::from_watermarks(watermarks)),
        })
    }

    fn max_admissions(&self, session: Option<&SessionId>) -> usize {
        if session.is_some() {
            self.policy.max_admissions_per_session_generation.get()
        } else {
            self.policy.max_sessionless_admissions_per_generation.get()
        }
    }

    fn pin_lease(
        self: &Arc<Self>,
        session: Option<&SessionId>,
        generation: AdmissionGeneration,
    ) -> Result<AdmissionLease, ()> {
        let mut state = self.state.lock().map_err(|_| ())?;
        state.scope_mut(session).pin(generation);
        Ok(AdmissionLease {
            coordinator: Arc::clone(self),
            session: session.cloned(),
            generation,
        })
    }

    pub(crate) async fn prepare_submission<S: Store + Send + Sync + 'static>(
        self: &Arc<Self>,
        store: &S,
        owner: &Owner,
        request: Submission,
    ) -> Supervised<(Submission, AdmissionLease), S::Error> {
        let session = request.session().cloned();
        if request.has_explicit_generation() {
            let lease = self
                .pin_lease(session.as_ref(), request.generation())
                .map_err(|()| SupervisionError::Unknown)?;
            return Ok((request, lease));
        }
        let mut probed = std::collections::BTreeSet::new();
        loop {
            let candidates = {
                let mut state = self.state.lock().map_err(|_| SupervisionError::Unknown)?;
                let max_admissions = self.max_admissions(session.as_ref());
                let scope = state.scope_mut(session.as_ref());
                let rotate = scope.should_rotate(max_admissions, &self.policy, Instant::now());
                let mut list: Vec<AdmissionGeneration> = scope
                    .sealed_unretired
                    .iter()
                    .copied()
                    .filter(|g| !probed.contains(g))
                    .collect();
                if rotate && !probed.contains(&scope.current) {
                    list.push(scope.current);
                }
                if list.is_empty() {
                    if rotate {
                        scope.rotate().map_err(|()| SupervisionError::Limit)?;
                    }
                    let chosen = scope.current;
                    scope.pin(chosen);
                    return Ok((
                        request.assign_generation(chosen),
                        AdmissionLease {
                            coordinator: Arc::clone(self),
                            session,
                            generation: chosen,
                        },
                    ));
                }
                list
            };
            for generation in candidates {
                probed.insert(generation);
                // Pin BEFORE probing receipt so concurrent reclamation cannot erase it (B4-A-03).
                let lease = self
                    .pin_lease(session.as_ref(), generation)
                    .map_err(|()| SupervisionError::Unknown)?;
                let candidate = request.clone().assign_generation(generation);
                match store.receipt(owner, &candidate).await {
                    Ok(Some(_)) => return Ok((candidate, lease)),
                    Ok(None) => drop(lease),
                    Err(StoreError::Retired) => {
                        drop(lease);
                        if let Ok(mut state) = self.state.lock() {
                            state
                                .scope_mut(session.as_ref())
                                .sealed_unretired
                                .retain(|&g| g != generation);
                        }
                    }
                    Err(error) => return Err(store_error(error)),
                }
            }
        }
    }

    pub(crate) fn record_fresh(
        &self,
        session: Option<&SessionId>,
        generation: AdmissionGeneration,
        retained_bytes: usize,
    ) {
        if let Ok(mut state) = self.state.lock() {
            let scope = state.scope_mut(session);
            if scope.current == generation {
                scope.admissions_in_gen = scope.admissions_in_gen.saturating_add(1);
                scope.retained_bytes_in_gen =
                    scope.retained_bytes_in_gen.saturating_add(retained_bytes);
            }
        }
    }

    pub(crate) fn pin_observation(
        &self,
        session: Option<&SessionId>,
        execution: ExecutionId,
        generation: AdmissionGeneration,
    ) {
        if let Ok(mut state) = self.state.lock()
            && !state.observation_pins.contains_key(&execution)
        {
            state.scope_mut(session).pin(generation);
            state
                .observation_pins
                .insert(execution, (session.cloned(), generation));
        }
    }

    pub(crate) fn acknowledge_observation(&self, execution: &ExecutionId) -> Option<Unpinned> {
        let mut state = self.state.lock().ok()?;
        let (session, generation) = state.observation_pins.remove(execution)?;
        state.scope_mut(session.as_ref()).unpin(generation);
        Some(session.map_or(Unpinned::Sessionless, Unpinned::Session))
    }

    pub(crate) async fn probe_replay<S: Store + Send + Sync + 'static>(
        self: &Arc<Self>,
        store: &S,
        owner: &Owner,
        request: &Submission,
    ) -> Supervised<Option<ExecutionId>, S::Error> {
        if request.has_explicit_generation() {
            let _lease = self
                .pin_lease(request.session(), request.generation())
                .map_err(|()| SupervisionError::Unknown)?;
            return store.receipt(owner, request).await.map_err(store_error);
        }
        let candidates = {
            let mut state = self.state.lock().map_err(|_| SupervisionError::Unknown)?;
            let scope = state.scope_mut(request.session());
            let mut list = scope.sealed_unretired.clone();
            list.push(scope.current);
            list
        };
        for generation in candidates {
            let _lease = self
                .pin_lease(request.session(), generation)
                .map_err(|()| SupervisionError::Unknown)?;
            let probe = request.clone().assign_generation(generation);
            match store.receipt(owner, &probe).await {
                Ok(Some(id)) => return Ok(Some(id)),
                Ok(None) | Err(StoreError::Retired) => {}
                Err(error) => return Err(store_error(error)),
            }
        }
        Ok(None)
    }

    pub(crate) async fn create_session<S: Store + Send + Sync + 'static>(
        &self,
        store: &S,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
        policy: Option<&SessionAgentBinding>,
    ) -> Supervised<SessionId, S::Error> {
        let generation = {
            let mut state = self.state.lock().map_err(|_| SupervisionError::Unknown)?;
            if let Some((_, existing_gen)) = state.open_session_keys.get(key) {
                *existing_gen
            } else {
                if state.closed_in_gen >= self.policy.max_closed_sessions_per_generation.get() {
                    let prev = state.session_gen;
                    let next = prev.next().ok_or(SupervisionError::Limit)?;
                    state.sealed_closed.push(prev);
                    state.session_gen = next;
                    state.closed_in_gen = 0;
                }
                state.session_gen
            }
        };
        let created = match policy {
            Some(policy) => {
                store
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
                store
                    .create_in_generation(owner, key, fingerprint, session, generation)
                    .await
            }
        }
        .map_err(store_error)?;
        if let Ok(mut state) = self.state.lock() {
            state
                .open_session_keys
                .insert(key.clone(), (created.clone(), generation));
            state.open_session_gens.insert(created.clone(), generation);
            state
                .sessions
                .entry(created.clone())
                .or_insert_with(|| ScopeEpoch::new(generation, Vec::new()));
        }
        Ok(created)
    }

    pub(crate) fn on_session_closed(&self, session: &SessionId) {
        if let Ok(mut state) = self.state.lock() {
            let Some(closed_gen) = state.open_session_gens.remove(session) else {
                return;
            };
            state.open_session_keys.retain(|_, (id, _)| id != session);
            state.sessions.remove(session);
            if closed_gen != state.session_gen {
                if closed_gen < state.session_gen && !state.sealed_closed.contains(&closed_gen) {
                    state.sealed_closed.push(closed_gen);
                    state.sealed_closed.sort();
                }
                return;
            }
            state.closed_in_gen = state.closed_in_gen.saturating_add(1);
            if state.closed_in_gen >= self.policy.max_closed_sessions_per_generation.get()
                && let Some(next) = state.session_gen.next()
            {
                let prev = state.session_gen;
                state.sealed_closed.push(prev);
                state.session_gen = next;
                state.closed_in_gen = 0;
            }
        }
    }
}
