//! In-memory state and RAII leases for [`super::GenerationCoordinator`].

use std::{collections::HashMap, sync::Arc, time::Instant};

use crate::{AdmissionGeneration, GenerationWatermarks, RequestKey, SessionId};

use super::{GenerationCoordinator, GenerationPolicy};

const MAX_HYDRATED_SEALED: u64 = 4096;

pub(super) struct ScopeEpoch {
    pub(super) current: AdmissionGeneration,
    pub(super) admissions_in_gen: usize,
    pub(super) retained_bytes_in_gen: usize,
    pub(super) opened_at: Instant,
    pub(super) sealed_unretired: Vec<AdmissionGeneration>,
    pub(super) in_flight: HashMap<AdmissionGeneration, usize>,
}

impl ScopeEpoch {
    pub(super) fn new(
        current: AdmissionGeneration,
        sealed_unretired: Vec<AdmissionGeneration>,
    ) -> Self {
        Self {
            current,
            admissions_in_gen: 0,
            retained_bytes_in_gen: 0,
            opened_at: Instant::now(),
            sealed_unretired,
            in_flight: HashMap::new(),
        }
    }

    pub(super) fn pin(&mut self, generation: AdmissionGeneration) {
        let entry = self.in_flight.entry(generation).or_insert(0);
        *entry = entry.saturating_add(1);
    }

    pub(super) fn unpin(&mut self, generation: AdmissionGeneration) {
        if let Some(count) = self.in_flight.get_mut(&generation) {
            if *count <= 1 {
                self.in_flight.remove(&generation);
            } else {
                *count = count.saturating_sub(1);
            }
        }
    }

    pub(super) fn should_rotate(
        &self,
        max_admissions: usize,
        policy: &GenerationPolicy,
        now: Instant,
    ) -> bool {
        if self.admissions_in_gen >= max_admissions {
            return true;
        }
        if let Some(limit) = policy.max_retained_bytes_per_generation
            && self.retained_bytes_in_gen >= limit.get()
        {
            return true;
        }
        if let Some(max_age) = policy.max_generation_age
            && now
                .checked_duration_since(self.opened_at)
                .is_some_and(|age| age >= max_age)
        {
            return true;
        }
        false
    }

    pub(super) fn rotate(&mut self) -> Result<AdmissionGeneration, ()> {
        let next = self.current.next().ok_or(())?;
        self.sealed_unretired.push(self.current);
        self.current = next;
        self.admissions_in_gen = 0;
        self.retained_bytes_in_gen = 0;
        self.opened_at = Instant::now();
        Ok(next)
    }

    pub(super) fn reclaim_candidates(&self) -> Vec<AdmissionGeneration> {
        let mut eligible = Vec::new();
        for &generation in &self.sealed_unretired {
            if self.in_flight.get(&generation).copied().unwrap_or(0) > 0 {
                break;
            }
            if let Some(floor) = generation.next() {
                eligible.push(floor);
            }
        }
        eligible.reverse();
        eligible
    }
}

pub(super) struct EpochState {
    pub(super) session_gen: AdmissionGeneration,
    pub(super) closed_in_gen: usize,
    pub(super) sealed_closed: Vec<AdmissionGeneration>,
    pub(super) open_session_keys: HashMap<RequestKey, (SessionId, AdmissionGeneration)>,
    pub(super) open_session_gens: HashMap<SessionId, AdmissionGeneration>,
    pub(super) sessionless: ScopeEpoch,
    pub(super) sessions: HashMap<SessionId, ScopeEpoch>,
}

impl EpochState {
    pub(super) fn from_watermarks(watermarks: Option<GenerationWatermarks>) -> Self {
        let wm = watermarks.unwrap_or_default();
        let sess_floor = wm.scope_floor.max(wm.closed_floor);
        let session_gen = sess_floor.max(wm.highest_session_generation);
        let sealed_closed = sealed_range(sess_floor, session_gen);
        let sl_floor = wm.scope_floor.max(wm.sessionless_floor);
        let sl_current = sl_floor.max(wm.highest_sessionless_generation);
        let sessionless = ScopeEpoch::new(sl_current, sealed_range(sl_floor, sl_current));
        let mut sessions = HashMap::new();
        for (id, floor, highest) in wm.sessions {
            let start = wm.scope_floor.max(floor);
            let current = start.max(highest);
            sessions.insert(id, ScopeEpoch::new(current, sealed_range(start, current)));
        }
        Self {
            session_gen,
            closed_in_gen: 0,
            sealed_closed,
            open_session_keys: HashMap::new(),
            open_session_gens: HashMap::new(),
            sessionless,
            sessions,
        }
    }

    pub(super) fn scope_mut(&mut self, session: Option<&SessionId>) -> &mut ScopeEpoch {
        match session {
            Some(id) => self
                .sessions
                .entry(id.clone())
                .or_insert_with(|| ScopeEpoch::new(self.session_gen, Vec::new())),
            None => &mut self.sessionless,
        }
    }
}

pub(super) fn sealed_range(
    floor: AdmissionGeneration,
    current: AdmissionGeneration,
) -> Vec<AdmissionGeneration> {
    if current <= floor {
        return Vec::new();
    }
    let span = current.get().saturating_sub(floor.get());
    let start = if span > MAX_HYDRATED_SEALED {
        current.get().saturating_sub(MAX_HYDRATED_SEALED)
    } else {
        floor.get()
    };
    (start..current.get())
        .map(AdmissionGeneration::new)
        .collect()
}

/// RAII pin preventing retirement of an admission generation while dispatch/execution runs.
pub(crate) struct AdmissionLease {
    pub(super) coordinator: Arc<GenerationCoordinator>,
    pub(super) session: Option<SessionId>,
    pub(super) generation: AdmissionGeneration,
}

impl AdmissionLease {
    pub(crate) const fn generation(&self) -> AdmissionGeneration {
        self.generation
    }
}

impl Drop for AdmissionLease {
    fn drop(&mut self) {
        if let Ok(mut state) = self.coordinator.state.lock() {
            state
                .scope_mut(self.session.as_ref())
                .unpin(self.generation);
        }
    }
}
